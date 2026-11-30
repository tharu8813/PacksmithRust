//! Bounded Ogg Vorbis inspection and explicit audio playback.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Pos2,Stroke,Vec2,Ui};
use rodio::{OutputStream,OutputStreamHandle,Sink,Source};
use lewton::inside_ogg::OggStreamReader;
use std::{io::Cursor,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
const MAX_INPUT:usize=32*1024*1024;
const MAX_SAMPLES:u64=24_000_000;
const MAX_PACKETS:usize=1_000_000;
const MAX_BINS:usize=2048;
const MAX_CHANNELS:usize=8;
static WORKER:AtomicBool=AtomicBool::new(false);
pub(crate) struct Lease;
impl Lease{
    pub(crate) fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)}
}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
struct Peak{low:i16,high:i16}
impl Peak{
    fn add(&mut self,v:i16){self.low=self.low.min(v);self.high=self.high.max(v);}
    fn merge(self,b:Self)->Self{Self{low:self.low.min(b.low),high:self.high.max(b.high)}}
}
#[derive(Clone)]
struct Wave{
    channels:usize,frames:u64,span:u64,filled:u64,current:[Peak;MAX_CHANNELS],bins:Vec<[Peak;MAX_CHANNELS]>,peak:u16,
}
impl Wave{
    fn new(channels:usize)->Result<Self>{
        if !(1..=MAX_CHANNELS).contains(&channels){bail!("Unsupported channel count");}
        Ok(Self{channels,frames:0,span:128,filled:0,current:[Peak::default();MAX_CHANNELS],bins:vec![],peak:0})
    }
    fn compact(&mut self){
        // Triggered only at an even full bin count and a completed bucket.
        for i in 0..self.bins.len()/2{
            let a=self.bins[i*2];let b=self.bins[i*2+1];
            self.bins[i]=std::array::from_fn(|c|a[c].merge(b[c]));
        }
        self.bins.truncate(self.bins.len()/2);self.span*=2;
    }
    fn push(&mut self,packet:&[i16],cancel:&AtomicBool)->Result<()>{
        if packet.len()%self.channels!=0{bail!("Incomplete interleaved frame");}
        let incoming=(packet.len()/self.channels)as u64;
        if self.frames.saturating_add(incoming).saturating_mul(self.channels as u64)>MAX_SAMPLES{bail!("Decoded sample limit exceeded (24 million scalar samples)");}
        for (i,frame) in packet.chunks_exact(self.channels).enumerate(){
            if i%4096==0&&cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            for (c,&v) in frame.iter().enumerate(){self.current[c].add(v);self.peak=self.peak.max(v.unsigned_abs());}
            self.frames+=1;self.filled+=1;
            if self.filled==self.span{
                self.bins.push(self.current);self.current=[Peak::default();MAX_CHANNELS];self.filled=0;
                if self.bins.len()==MAX_BINS{self.compact();}
            }
        }
        Ok(())
    }
    fn finish(mut self)->Self{if self.filled>0{self.bins.push(self.current);self.filled=0;}self}
}
#[derive(Clone)]
struct Analysis{rate:u32,wave:Wave}
#[cfg(test)]
fn analyze(bytes:Vec<u8>,cancel:&AtomicBool)->Result<Analysis>{
    decode(bytes,cancel,false).map(|(a,_)|a)
}
// Vorbis granule positions count PCM frames per channel. The first three
// completed packets are headers; track pages completing audio packets only.
// Lewton 0.10.2 can miss EOS trimming when all audio fits on the first page
// (upstream issue #106). Limit the workaround to that layout.
#[derive(Clone,Copy,Debug)]
struct OggTimeline{end:u64,audio_pages:usize}
fn ogg_timeline(bytes:&[u8],cancel:&AtomicBool)->Result<OggTimeline>{
    let mut pos=0usize;let mut serial=None;let mut seq=0u32;
    let mut packets=0usize;let mut audio_pages=0usize;
    while pos<bytes.len(){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let h=bytes.get(pos..pos+27).context("Truncated Ogg page header")?;
        if &h[..4]!=b"OggS"||h[4]!=0||h[5]&!7!=0{bail!("Invalid Ogg page header");}
        let flags=h[5];let gp=u64::from_le_bytes(h[6..14].try_into().unwrap());
        let id=u32::from_le_bytes(h[14..18].try_into().unwrap());
        let page=u32::from_le_bytes(h[18..22].try_into().unwrap());
        if let Some(previous)=serial{
            if previous!=id||flags&2!=0{bail!("Chained or multiplexed Ogg streams are not supported");}
            if page!=seq{bail!("Nonconsecutive Ogg page sequence");}
        }else{
            if flags&2==0||page!=0{bail!("Missing Ogg stream beginning");}
            serial=Some(id);
        }
        seq=page.wrapping_add(1);
        let table=bytes.get(pos+27..pos+27+h[26]as usize).context("Truncated Ogg lacing table")?;
        let size=table.iter().map(|&x|x as usize).sum::<usize>();
        let completed=table.iter().filter(|&&x|x<255).count();
        packets+=completed;
        if completed>0&&packets>3{audio_pages+=1;}
        pos+=27+table.len()+size;
        if pos>bytes.len(){bail!("Truncated Ogg page payload");}
        if flags&4!=0{
            if pos!=bytes.len()||packets<=3||audio_pages==0||gp==0||gp>i64::MAX as u64{bail!("Invalid Ogg stream ending");}
            return Ok(OggTimeline{end:gp,audio_pages});
        }
    }
    bail!("Missing Ogg end-of-stream page")
}
fn decode(bytes:Vec<u8>,cancel:&AtomicBool,playback:bool)->Result<(Analysis,Vec<i16>)>{
    if bytes.len()>MAX_INPUT{bail!("OGG exceeds 32 MiB analysis limit");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let timeline=ogg_timeline(&bytes,cancel)?;
    let mut reader=OggStreamReader::new(Cursor::new(bytes)).context("Invalid or unsupported Ogg Vorbis header")?;
    let rate=reader.ident_hdr.audio_sample_rate;
    let channels=reader.ident_hdr.audio_channels as usize;
    if !(1..=192_000).contains(&rate){bail!("Unsupported sample rate");}
    if playback&&channels>2{bail!("Playback supports mono/stereo only; multichannel waveform analysis is available");}
    let serial=reader.stream_serial();
    let mut wave=Wave::new(channels)?;
    let mut pcm=Vec::new();
    let mut decoded=0u64;
    for _ in 0..MAX_PACKETS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let packet=reader.read_dec_packet_itl().context("Vorbis packet decode failed")?;
        if reader.stream_serial()!=serial{bail!("Chained Vorbis streams are not supported");}
        let Some(packet)=packet else{
            if wave.frames==0{bail!("No audio samples");}
            if timeline.audio_pages==1&&(wave.frames!=timeline.end||decoded.saturating_sub(timeline.end)>8192){
                bail!("Single-page Vorbis frame mismatch: decoded {decoded}, declared {}",timeline.end);
            }
            return Ok((Analysis{rate,wave:wave.finish()},pcm));
        };
        if packet.len()%channels!=0{bail!("Incomplete interleaved frame");}
        decoded=decoded.saturating_add((packet.len()/channels)as u64);
        // Only discard trailing codec padding for a single audio page; never
        // invent missing samples. Continue decoding to EOF for error detection.
        let packet=if timeline.audio_pages==1{
            let keep=timeline.end.saturating_sub(wave.frames).min((packet.len()/channels)as u64)as usize*channels;
            &packet[..keep]
        }else{&packet[..]};
        wave.push(packet,cancel)?;
        if playback{
            let needed=pcm.len()+packet.len();
            if needed>pcm.capacity(){
                let target=needed.max(pcm.capacity().saturating_mul(2)).min(MAX_SAMPLES as usize);
                pcm.try_reserve_exact(target-pcm.len()).context("PCM allocation failed")?;
            }
            pcm.extend_from_slice(packet);
        }
    }
    bail!("OGG packet limit exceeded")
}
pub(crate) fn decode_for_event(bytes:Vec<u8>,cancel:&AtomicBool)->Result<(u16,u32,Vec<i16>)>{
    let (a,pcm)=decode(bytes,cancel,true)?;
    Ok((a.wave.channels as u16,a.rate,pcm))
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
enum LoopMode{#[default] Off,Full,Region}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Range{start:u64,end:u64}
impl Range{
    fn new(start:u64,end:u64,total:u64)->Option<Self>{
        let start=start.min(total);let end=end.min(total);
        (start<end).then_some(Self{start,end})
    }
    fn position(self,frame:u64)->u64{if frame<self.start||frame>=self.end{self.start}else{frame}}
}
fn time_frame(seconds:f64,rate:u32,total:u64)->u64{
    if !seconds.is_finite(){return 0;}
    (seconds.max(0.)*rate as f64).round().min(total as f64)as u64
}
// All view/selection coordinates refer to decoded PCM frames, never pixel or bucket indices.
#[derive(Clone,Copy,Debug)]
struct WaveView{zoom:u32,start:u64}
impl Default for WaveView{fn default()->Self{Self{zoom:1,start:0}}}
impl WaveView{
    fn width(self,total:u64,bucket:u64)->u64{
        let minimum=bucket.saturating_mul(8).min(total).max(1);
        total.div_ceil(self.zoom.clamp(1,32)as u64).max(minimum).min(total)
    }
    fn range(self,total:u64,bucket:u64)->Range{
        let width=self.width(total,bucket);
        let start=self.start.min(total.saturating_sub(width));
        Range{start,end:start+width}
    }
    fn set_zoom(&mut self,zoom:u32,total:u64,bucket:u64){
        let old=self.range(total,bucket);
        let center=old.start+(old.end-old.start)/2;
        self.zoom=zoom.clamp(1,32);
        let width=self.width(total,bucket);
        self.start=center.saturating_sub(width/2).min(total.saturating_sub(width));
    }
}
fn fraction_frame(range:Range,t:f64)->u64{
    if !t.is_finite(){return range.start;}
    range.start+((range.end-range.start)as f64*t.clamp(0.,1.)).round()as u64
}
fn selection(a:u64,b:u64,total:u64)->Option<Range>{Range::new(a.min(b),a.max(b),total)}
fn frame_x(rect:egui::Rect,view:Range,frame:u64)->f32{
    let t=(frame.clamp(view.start,view.end)-view.start)as f64/(view.end-view.start).max(1)as f64;
    rect.left()+rect.width()*t as f32
}
fn paint_range(painter:&egui::Painter,rect:egui::Rect,view:Range,range:Range,color:Color32){
    if let Some(r)=Range::new(range.start.max(view.start),range.end.min(view.end),view.end){
        painter.rect_filled(egui::Rect::from_min_max(Pos2::new(frame_x(rect,view,r.start),rect.top()),Pos2::new(frame_x(rect,view,r.end),rect.bottom())),0.,color);
    }
}
impl Wave{
    fn envelope(&self,range:Range,ch:usize)->Peak{
        let first=(range.start/self.span)as usize;
        let end=(range.end.div_ceil(self.span)as usize).min(self.bins.len());
        if first>=end||ch>=self.channels{return Peak::default();}
        self.bins[first..end].iter().fold(Peak::default(),|acc,p|acc.merge(p[ch]))
    }
}
struct ClipSource{pcm:Arc<Vec<i16>>,channels:u16,rate:u32,index:usize,start:usize,end:usize,repeat:bool}
impl ClipSource{
    fn new(pcm:Arc<Vec<i16>>,channels:u16,rate:u32,start:u64,range:Range,repeat:bool)->Result<Self>{
        if !(1..=2).contains(&channels)||rate==0||pcm.len()%channels as usize!=0||range.start>=range.end||range.end> (pcm.len()/channels as usize)as u64{bail!("Invalid clip range");}
        let channels_usize=channels as usize;
        Ok(Self{pcm,channels,rate,index:range.position(start)as usize*channels_usize,start:range.start as usize*channels_usize,end:range.end as usize*channels_usize,repeat})
    }
}
impl Iterator for ClipSource{
    type Item=i16;
    fn next(&mut self)->Option<i16>{
        if self.index>=self.end{if !self.repeat{return None;}self.index=self.start;}
        let sample=self.pcm[self.index];self.index+=1;Some(sample)
    }
    fn size_hint(&self)->(usize,Option<usize>){if self.repeat{(usize::MAX,None)}else{let n=self.end-self.index;(n,Some(n))}}
}
impl Source for ClipSource{
    fn current_frame_len(&self)->Option<usize>{if self.repeat{None}else{Some(self.end-self.index)}}
    fn channels(&self)->u16{self.channels}
    fn sample_rate(&self)->u32{self.rate}
    fn total_duration(&self)->Option<Duration>{if self.repeat{None}else{Some(Duration::from_secs_f64((self.end-self.index)as f64/self.channels as f64/self.rate as f64))}}
}
struct Playback{
    sink:Sink,handle:OutputStreamHandle,
    _stream:OutputStream,
    pcm:Arc<Vec<i16>>,channels:u16,rate:u32,range:Range,repeat:bool,origin:u64,
}
impl Playback{
    fn new(a:&Analysis,pcm:Arc<Vec<i16>>,volume:u32,start:u64,range:Range,repeat:bool)->Result<Self>{
        let channels=a.wave.channels as u16;
        if !(1..=2).contains(&channels)||pcm.is_empty()||pcm.len()as u64!=a.wave.frames*channels as u64{bail!("Invalid playback PCM");}
        let (stream,handle)=OutputStream::try_default().context("No usable default audio output device")?;
        let sink=Sink::try_new(&handle).context("Cannot create audio output")?;
        let mut p=Self{sink,handle,_stream:stream,pcm,channels,rate:a.rate,range,repeat,origin:0};
        p.restart(start,range,repeat,volume,false)?;Ok(p)
    }
    fn restart(&mut self,start:u64,range:Range,repeat:bool,volume:u32,paused:bool)->Result<()>{
        let origin=range.position(start);
        let source=ClipSource::new(self.pcm.clone(),self.channels,self.rate,origin,range,repeat)?;
        let sink=Sink::try_new(&self.handle).context("Cannot create audio output")?;
        sink.pause();sink.set_volume(volume_gain(volume));sink.append(source);
        self.sink.stop();self.sink=sink;
        self.range=range;self.repeat=repeat;self.origin=origin;
        if !paused{self.sink.play();}Ok(())
    }
    fn position(&self)->f64{
        let elapsed=(self.sink.get_pos().as_secs_f64()*self.rate as f64).floor().max(0.)as u64;
        let frame=if self.repeat{self.range.start+(self.origin-self.range.start+elapsed)%(self.range.end-self.range.start)}else{self.origin.saturating_add(elapsed).min(self.range.end)};
        frame as f64/self.rate as f64
    }
}
impl Drop for Playback{fn drop(&mut self){self.sink.stop();}}
fn volume_gain(percent:u32)->f32{percent.min(100)as f32/100.}
// Only one document may retain an editable PCM draft, including its history.
static DRAFT_ACTIVE:AtomicBool=AtomicBool::new(false);
struct DraftLease;
impl DraftLease{
    fn acquire()->Option<Self>{DRAFT_ACTIVE.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)}
}
impl Drop for DraftLease{fn drop(&mut self){DRAFT_ACTIVE.store(false,Ordering::Release);}}
const HISTORY_BYTES:usize=96*1024*1024;
const HISTORY_COUNT:usize=8;
#[derive(Clone)]
struct Snapshot{pcm:Arc<Vec<i16>>,analysis:Analysis,revision:u64}
impl Snapshot{fn bytes(&self)->usize{self.pcm.capacity()*2}}
struct Draft{current:Snapshot,undo:Vec<Snapshot>,redo:Vec<Snapshot>,next_revision:u64,_lease:DraftLease}
impl Draft{
    fn new(a:Analysis,pcm:Vec<i16>,lease:DraftLease)->Self{
        Self{current:Snapshot{pcm:Arc::new(pcm),analysis:a,revision:0},undo:vec![],redo:vec![],next_revision:1,_lease:lease}
    }
    fn trim_history(&mut self){
        while self.undo.len()+self.redo.len()>HISTORY_COUNT||self.undo.iter().chain(&self.redo).map(Snapshot::bytes).sum::<usize>()>HISTORY_BYTES{
            if !self.undo.is_empty(){self.undo.remove(0);}else if !self.redo.is_empty(){self.redo.remove(0);}else{break;}
        }
    }
    fn apply(&mut self,mut next:Snapshot){
        next.revision=self.next_revision;self.next_revision=self.next_revision.saturating_add(1);
        self.undo.push(std::mem::replace(&mut self.current,next));self.redo.clear();self.trim_history();
    }
    fn undo(&mut self)->bool{
        if let Some(previous)=self.undo.pop(){self.redo.push(std::mem::replace(&mut self.current,previous));self.trim_history();true}else{false}
    }
    fn redo(&mut self)->bool{
        if let Some(next)=self.redo.pop(){self.undo.push(std::mem::replace(&mut self.current,next));self.trim_history();true}else{false}
    }
}
#[derive(Clone,Copy,Debug)]
enum Edit{Keep,Delete,Silence,Gain(u32),Normalize,FadeIn,FadeOut}
fn transform(source:&Snapshot,r:Range,op:Edit,cancel:&AtomicBool)->Result<Option<Snapshot>>{
    let ch=source.analysis.wave.channels;let frames=source.analysis.wave.frames;
    if !(1..=2).contains(&ch)||source.pcm.len()as u64!=frames*ch as u64||Range::new(r.start,r.end,frames)!=Some(r){bail!("Invalid audio edit range");}
    let start=r.start as usize*ch;let end=r.end as usize*ch;
    let count=match op{Edit::Keep=>end-start,Edit::Delete=>source.pcm.len()-(end-start),_=>source.pcm.len()};
    if count==0{bail!("Cannot delete the entire clip");}
    let mut out=Vec::new();out.try_reserve_exact(count).context("Edited PCM allocation failed")?;
    let mut peak=0u16;
    if matches!(op,Edit::Normalize){
        for (i,v) in source.pcm[start..end].iter().enumerate(){
            if i%4096==0&&cancel.load(Ordering::Relaxed){bail!("Cancelled");}
            peak=peak.max(v.unsigned_abs());
        }
    }
    let span=r.end-r.start;
    for (i,frame) in source.pcm.chunks_exact(ch).enumerate(){
        if i%4096==0&&cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let i=i as u64;let inside=i>=r.start&&i<r.end;
        if matches!(op,Edit::Keep)&&!inside||matches!(op,Edit::Delete)&&inside{continue;}
        let factor=if inside{match op{
            Edit::Silence=>0.,
            Edit::Gain(p)=>p.min(400)as f64/100.,
            Edit::Normalize=>if peak>0{32767.*0.95/peak as f64}else{1.},
            Edit::FadeIn=>if span<=1{0.}else{(i-r.start)as f64/(span-1)as f64},
            Edit::FadeOut=>if span<=1{0.}else{(r.end-1-i)as f64/(span-1)as f64},
            _=>1.,
        }}else{1.};
        for &v in frame{out.push((v as f64*factor).round().clamp(i16::MIN as f64,i16::MAX as f64)as i16);}
    }
    if out==*source.pcm{return Ok(None);}
    let mut wave=Wave::new(ch)?;
    wave.push(&out,cancel)?;
    Ok(Some(Snapshot{pcm:Arc::new(out),analysis:Analysis{rate:source.analysis.rate,wave:wave.finish()},revision:0}))
}
// Explicitly cap encoded output before allocation; no temporary files or external encoder.
#[derive(Default)]
struct BoundedOgg(Vec<u8>);
impl std::io::Write for BoundedOgg{
    fn write(&mut self,b:&[u8])->std::io::Result<usize>{
        if self.0.len().saturating_add(b.len())>MAX_INPUT{return Err(std::io::Error::other("Encoded OGG exceeds 32 MiB"));}
        self.0.try_reserve(b.len()).map_err(|_|std::io::Error::other("Encoded OGG allocation failed"))?;
        self.0.extend_from_slice(b);Ok(b.len())
    }
    fn flush(&mut self)->std::io::Result<()>{Ok(())}
}
struct Encoded{bytes:Vec<u8>,analysis:Analysis,revision:u64,quality:u32}
fn encode_snapshot(s:&Snapshot,quality:u32,cancel:&AtomicBool)->Result<Encoded>{
    use std::num::{NonZeroU32,NonZeroU8};
    use vorbis_rs::{VorbisEncoderBuilder,VorbisBitrateManagementStrategy};
    let ch=s.analysis.wave.channels;let frames=s.analysis.wave.frames;
    if !(1..=2).contains(&ch)||frames==0||s.pcm.len()as u64!=frames*ch as u64||s.pcm.len()as u64>MAX_SAMPLES||quality>10{bail!("Invalid encoding parameters");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let rate=NonZeroU32::new(s.analysis.rate).context("Invalid sample rate")?;
    let channels=NonZeroU8::new(ch as u8).context("Invalid channel count")?;
    let mut builder=VorbisEncoderBuilder::new(rate,channels,BoundedOgg::default()).context("Vorbis encoder setup failed")?;
    builder.bitrate_management_strategy(VorbisBitrateManagementStrategy::QualityVbr{target_quality:quality as f32/10.});
    let mut encoder=builder.build().context("Vorbis encoder cannot encode this format")?;
    let mut planar=vec![Vec::<f32>::with_capacity(1024);ch];
    for block in s.pcm.chunks(1024*ch){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        for v in &mut planar{v.clear();}
        for frame in block.chunks_exact(ch){for (i,&v) in frame.iter().enumerate(){planar[i].push(v as f32/32768.);}}
        encoder.encode_audio_block(&planar).context("Vorbis encode failed")?;
    }
    let bytes=encoder.finish().context("Vorbis finalization failed")?.0;
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    // The encoder starts at frame zero, so the EOS granule must be exact.
    let timeline=ogg_timeline(&bytes,cancel)?;
    if timeline.end!=frames{bail!("Encoded Ogg EOS granule mismatch: expected {frames}, got {}",timeline.end);}
    // Verify the finalized stream with our independent decoder, without retaining a second PCM buffer.
    let (analysis,_)=decode(bytes.clone(),cancel,false).context("Encoded OGG verification failed")?;
    if analysis.rate!=s.analysis.rate||analysis.wave.channels!=ch||analysis.wave.frames!=frames{
        bail!("Encoded stream mismatch: expected {frames} frames/{ch} channels/{} Hz, got {} frames/{} channels/{} Hz",s.analysis.rate,analysis.wave.frames,analysis.wave.channels,analysis.rate);
    }
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    Ok(Encoded{bytes,analysis,revision:s.revision,quality})
}
struct EncodePending{rx:mpsc::Receiver<Result<Encoded>>,cancel:Arc<AtomicBool>}
// Recovery snapshots are project-private, source-bound, checksummed PCM.
// Stream in small blocks rather than allocating a second entire PCM buffer.
const RECOVERY_MAGIC:&[u8;8]=b"PSPCM001";
const RECOVERY_HEADER:usize=8+20+4+2+8;
fn source_hash(bytes:&[u8])->[u8;20]{
    use sha1::{Sha1,Digest};
    Sha1::digest(bytes).into()
}
fn write_recovery(path:&std::path::Path,source:[u8;20],s:&Snapshot,overwrite:bool,cancel:&AtomicBool)->Result<()>{
    use std::io::Write;use sha1::{Sha1,Digest};
    let ch=s.analysis.wave.channels;let frames=s.analysis.wave.frames;let rate=s.analysis.rate;
    if !(1..=2).contains(&ch)||!(1..=192_000).contains(&rate)||frames==0||frames.checked_mul(ch as u64)!=Some(s.pcm.len()as u64)||s.pcm.len()as u64>MAX_SAMPLES{bail!("Invalid recovery PCM");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let parent=path.parent().context("Missing recovery parent")?;
    std::fs::create_dir_all(parent)?;
    let mut file=tempfile::NamedTempFile::new_in(parent)?;
    let mut header=Vec::with_capacity(RECOVERY_HEADER);
    header.extend_from_slice(RECOVERY_MAGIC);header.extend_from_slice(&source);header.extend_from_slice(&rate.to_le_bytes());header.extend_from_slice(&(ch as u16).to_le_bytes());header.extend_from_slice(&frames.to_le_bytes());
    let mut hash=Sha1::new();hash.update(&header);file.write_all(&header)?;
    let mut block=Vec::with_capacity(8192);
    for samples in s.pcm.chunks(4096){
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        block.clear();for v in samples{block.extend_from_slice(&v.to_le_bytes());}
        hash.update(&block);file.write_all(&block)?;
    }
    file.write_all(&hash.finalize())?;file.as_file().sync_all()?;
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    if overwrite{file.persist(path)?;}else{file.persist_noclobber(path)?;}
    Ok(())
}
fn read_recovery(path:&std::path::Path,source:[u8;20],cancel:&AtomicBool)->Result<Snapshot>{
    use std::io::Read;use sha1::{Sha1,Digest};
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let mut file=std::fs::File::open(path)?;
    let meta=file.metadata()?;
    if !meta.is_file()||meta.len()>RECOVERY_HEADER as u64+MAX_SAMPLES*2+20{bail!("Recovery file exceeds limit");}
    let mut header=[0u8;RECOVERY_HEADER];file.read_exact(&mut header)?;
    if &header[..8]!=RECOVERY_MAGIC||header[8..28]!=source{bail!("Recovery source mismatch or unsupported version");}
    let rate=u32::from_le_bytes(header[28..32].try_into().unwrap());
    let ch=u16::from_le_bytes(header[32..34].try_into().unwrap())as usize;
    let frames=u64::from_le_bytes(header[34..42].try_into().unwrap());
    if !(1..=2).contains(&ch)||!(1..=192_000).contains(&rate)||frames==0{bail!("Invalid recovery format");}
    let count=frames.checked_mul(ch as u64).filter(|n|*n<=MAX_SAMPLES).context("Recovery sample limit exceeded")?;
    if meta.len()!=RECOVERY_HEADER as u64+count*2+20{bail!("Recovery length mismatch");}
    let mut pcm=Vec::new();pcm.try_reserve_exact(count as usize).context("Recovery PCM allocation failed")?;
    let mut hash=Sha1::new();hash.update(header);let mut wave=Wave::new(ch)?;
    let mut block=[0u8;8192];let mut remain=count as usize;
    while remain>0{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let n=remain.min(4096);file.read_exact(&mut block[..n*2])?;hash.update(&block[..n*2]);
        let start=pcm.len();for b in block[..n*2].chunks_exact(2){pcm.push(i16::from_le_bytes([b[0],b[1]]));}
        wave.push(&pcm[start..],cancel)?;remain-=n;
    }
    let mut expected=[0u8;20];file.read_exact(&mut expected)?;
    let actual:[u8;20]=hash.finalize().into();
    let mut trailing=[0u8;1];if actual!=expected||file.read(&mut trailing)?!=0{bail!("Recovery checksum or length mismatch");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    Ok(Snapshot{pcm:Arc::new(pcm),analysis:Analysis{rate,wave:wave.finish()},revision:1})
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum RecoveryAction{SaveManual,SaveAuto,RestoreManual,RestoreAuto,DeleteManual,DeleteAuto}
impl RecoveryAction{
    fn automatic(self)->bool{matches!(self,Self::SaveAuto|Self::RestoreAuto|Self::DeleteAuto)}
    fn restore(self)->bool{matches!(self,Self::RestoreManual|Self::RestoreAuto)}
    fn save(self)->bool{matches!(self,Self::SaveManual|Self::SaveAuto)}
}
const AUTO_DELAY:Duration=Duration::from_secs(5);
#[derive(Default)]
struct AutoCheckpoint{enabled:bool,observed:Option<(u64,Instant)>,attempted:bool}
impl AutoCheckpoint{
    fn observe(&mut self,revision:Option<u64>,now:Instant)->bool{
        let revision=revision.filter(|r|*r!=0);
        if !self.enabled||revision.is_none(){self.observed=None;self.attempted=false;return false;}
        let revision=revision.unwrap();
        if self.observed.is_none_or(|(r,_)|r!=revision){
            self.observed=Some((revision,now));self.attempted=false;
        }
        !self.attempted&&self.observed.is_some_and(|(_,t)|now.saturating_duration_since(t)>=AUTO_DELAY)
    }
    fn reset(&mut self){self.observed=None;self.attempted=false;}
}
enum RecoveryResult{Saved(bool),Restored(Snapshot),Deleted(bool)}
struct RecoveryPending{rx:mpsc::Receiver<Result<RecoveryResult>>,cancel:Arc<AtomicBool>,lease:Option<DraftLease>}
struct EditPending{rx:mpsc::Receiver<Result<Option<Snapshot>>>,cancel:Arc<AtomicBool>}
type DecodeResult=Result<(Analysis,Vec<i16>)>;
struct Pending{rx:mpsc::Receiver<DecodeResult>,cancel:Arc<AtomicBool>,playback:bool,editing:Option<DraftLease>}
pub struct Preview{
    result:Option<Analysis>,error:Option<String>,pending:Option<Pending>,
    playback:Option<Playback>,volume:u32,position:f64,loop_mode:LoopMode,region:Option<Range>,
    view:WaveView,selected:Option<Range>,drag_anchor:Option<(usize,u64)>,
    draft:Option<Draft>,edit_pending:Option<EditPending>,gain:u32,confirm_discard:bool,
    encode_pending:Option<EncodePending>,encoded:Option<Encoded>,quality:u32,confirm_encode:bool,
    recovery:Option<RecoveryPending>,recovery_notice:Option<String>,confirm_checkpoint:bool,source_fingerprint:Option<[u8;20]>,
    auto_checkpoint:AutoCheckpoint,confirm_delete_checkpoint:bool,
}
impl Default for Preview{
    fn default()->Self{Self{result:None,error:None,pending:None,playback:None,volume:50,position:0.,loop_mode:LoopMode::Off,region:None,view:Default::default(),selected:None,drag_anchor:None,draft:None,edit_pending:None,gain:100,confirm_discard:false,encode_pending:None,encoded:None,quality:5,confirm_encode:false,recovery:None,recovery_notice:None,confirm_checkpoint:false,source_fingerprint:None,auto_checkpoint:Default::default(),confirm_delete_checkpoint:false}}
}
impl Drop for Preview{fn drop(&mut self){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}if let Some(p)=&self.edit_pending{p.cancel.store(true,Ordering::Relaxed);}if let Some(p)=&self.encode_pending{p.cancel.store(true,Ordering::Relaxed);}if let Some(p)=&self.recovery{p.cancel.store(true,Ordering::Relaxed);}self.stop_playback();}}
impl Preview{
    pub fn stop_playback(&mut self){
        self.playback=None;self.position=0.;self.drag_anchor=None;
        if self.pending.as_ref().is_some_and(|p|p.playback){if let Some(p)=self.pending.take(){p.cancel.store(true,Ordering::Relaxed);}}
    }
    pub fn draft_dirty(&self)->bool{self.edit_pending.is_some()||self.encode_pending.is_some()||self.recovery.is_some()||self.draft.as_ref().is_some_and(|d|d.current.revision!=0)}
    fn busy(&self)->bool{self.pending.is_some()||self.edit_pending.is_some()||self.encode_pending.is_some()||self.recovery.is_some()}
    fn start(&mut self,bytes:&[u8],ctx:&egui::Context,playback:bool,editing:bool){
        if self.busy()||self.draft.is_some(){return;}
        if bytes.len()>MAX_INPUT{self.error=Some("OGG 분석 한도: 32 MiB".into());return;}
        let Some(lease)=Lease::acquire()else{self.error=Some("다른 사운드 분석이 진행 중입니다. 완료 후 다시 시도하세요.".into());return;};
        let draft_lease=if editing{match DraftLease::acquire(){Some(l)=>Some(l),None=>{self.error=Some("다른 탭의 오디오 편집 초안을 먼저 종료하세요.".into());return;}}}else{None};
        let position=self.position;
        self.stop_playback();self.position=position;
        let bytes=bytes.to_vec();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ctx.clone();
        let result=std::thread::Builder::new().name("vorbis-analysis".into()).spawn(move||{
            let result=decode(bytes,&cancel,playback||editing);drop(lease);let _=tx.send(result);ctx.request_repaint();
        });
        match result{Ok(_)=>{self.pending=Some(Pending{rx,cancel:flag,playback,editing:draft_lease});self.error=None;if !playback&&!editing{self.result=None;}},Err(e)=>self.error=Some(e.to_string())}
    }
    fn poll(&mut self){
        let Some(p)=self.pending.as_ref()else{return;};
        let result=match p.rx.try_recv(){
            Ok(r)=>r,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Audio analysis worker stopped")),Err(mpsc::TryRecvError::Empty)=>return,
        };
        let p=self.pending.take().unwrap();let cancelled=p.cancel.load(Ordering::Relaxed);let play=p.playback;
        if cancelled{return;}
        match result{
            Ok((a,pcm))=>{
                self.error=None;
                if let Some(lease)=p.editing{
                    self.draft=Some(Draft::new(a.clone(),pcm,lease));self.reset_edit_view();
                }else if play{
                    let (range,repeat)=self.range_for(&a);
                    let start=time_frame(self.position,a.rate,a.wave.frames);
                    match Playback::new(&a,Arc::new(pcm),self.volume,start,range,repeat){Ok(p)=>{self.position=p.position();self.playback=Some(p);},Err(e)=>self.error=Some(format!("{e:#}"))}
                }
                self.result=Some(a);
            },
            Err(e)=>self.error=Some(format!("{e:#}"))
        }
    }
    fn reset_edit_view(&mut self){
        self.stop_playback();self.loop_mode=LoopMode::Off;self.region=None;self.selected=None;self.view=Default::default();self.drag_anchor=None;
    }
    fn sync_draft(&mut self){
        self.encoded=None;self.confirm_encode=false;
        self.reset_edit_view();
        self.result=self.draft.as_ref().map(|d|d.current.analysis.clone());
    }
    fn play_draft(&mut self){
        let Some(d)=&self.draft else{return;};
        let a=&d.current.analysis;let (range,repeat)=self.range_for(a);
        let start=time_frame(self.position,a.rate,a.wave.frames);
        match Playback::new(a,d.current.pcm.clone(),self.volume,start,range,repeat){
            Ok(p)=>{self.position=p.position();self.playback=Some(p);self.error=None;},
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    fn edit(&mut self,op:Edit,ctx:&egui::Context){
        if self.busy(){return;}
        let (Some(d),Some(r))=(&self.draft,self.selected)else{return;};
        let Some(lease)=Lease::acquire()else{self.error=Some("다른 오디오 작업 진행 중".into());return;};
        let snapshot=d.current.clone();
        self.stop_playback();
        let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ctx.clone();
        match std::thread::Builder::new().name("audio-transform".into()).spawn(move||{
            let result=transform(&snapshot,r,op,&cancel);drop(lease);let _=tx.send(result);ctx.request_repaint();
        }){
            Ok(_)=>{self.edit_pending=Some(EditPending{rx,cancel:flag});self.error=None;},
            Err(e)=>self.error=Some(e.to_string()),
        }
    }
    fn poll_edit(&mut self){
        let Some(p)=&self.edit_pending else{return;};
        let result=match p.rx.try_recv(){
            Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Audio edit worker stopped")),
        };
        let cancelled=p.cancel.load(Ordering::Relaxed);self.edit_pending=None;
        if cancelled{return;}
        match result{
            Ok(Some(next))=>{if let Some(d)=&mut self.draft{d.apply(next);}self.sync_draft();self.error=None;},
            Ok(None)=>{},
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    fn encode_draft(&mut self,ctx:&egui::Context){
        if self.busy(){return;}
        let Some(d)=&self.draft else{return;};
        if d.current.revision==0{return;}
        let Some(lease)=Lease::acquire()else{self.error=Some("다른 오디오 작업 진행 중".into());return;};
        let snapshot=d.current.clone();let quality=self.quality;
        self.stop_playback();self.encoded=None;self.confirm_encode=false;
        let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ctx.clone();
        match std::thread::Builder::new().name("vorbis-encode".into()).spawn(move||{
            let result=encode_snapshot(&snapshot,quality,&cancel);drop(lease);let _=tx.send(result);ctx.request_repaint();
        }){
            Ok(_)=>{self.encode_pending=Some(EncodePending{rx,cancel:flag});self.error=None;},
            Err(e)=>self.error=Some(e.to_string()),
        }
    }
    fn poll_encode(&mut self){
        let Some(p)=&self.encode_pending else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Audio encoding worker stopped"))};
        let cancelled=p.cancel.load(Ordering::Relaxed);self.encode_pending=None;
        if cancelled{return;}
        match result{
            Ok(e) if self.draft.as_ref().is_some_and(|d|d.current.revision==e.revision)&&self.quality==e.quality=>{self.encoded=Some(e);self.error=None;},
            Ok(_)=>self.error=Some("인코딩 결과가 현재 초안과 일치하지 않습니다.".into()),
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    pub fn encoded_for_save(&self)->Result<&[u8]>{
        if self.busy(){bail!("오디오 작업이 진행 중입니다.");}
        let d=self.draft.as_ref().context("No audio draft")?;
        let e=self.encoded.as_ref().filter(|e|e.revision==d.current.revision&&e.quality==self.quality).context("현재 초안을 먼저 OGG로 인코딩하고 검증하세요.")?;
        Ok(&e.bytes)
    }
    // Called only after Project::save succeeds. On failure, retain all draft/history/encoded data.
    pub fn mark_encoded_saved(&mut self,bytes:&[u8]){
        if self.encoded_for_save().is_ok_and(|encoded|encoded==bytes){
            let e=self.encoded.take().unwrap();
            self.reset_edit_view();self.draft=None;self.result=Some(e.analysis);
            self.confirm_encode=false;self.confirm_discard=false;self.error=None;self.source_fingerprint=None;self.recovery_notice=None;self.confirm_checkpoint=false;self.auto_checkpoint.reset();self.confirm_delete_checkpoint=false;
        }
    }
    fn start_recovery(&mut self,ui:&Ui,project:&crate::core::Project,name:&str,bytes:&[u8],action:RecoveryAction)->Result<()>{
        if self.busy(){bail!("Audio worker is busy");}
        if bytes.len()>MAX_INPUT{bail!("Source OGG exceeds size limit");}
        let path=project.sound_draft_path(name,bytes,action.automatic())?;
        let fingerprint=source_hash(bytes);
        let snapshot=if action.restore(){
            if self.draft.is_some(){bail!("Discard current draft before restoring");}None
        }else if action.save(){Some(self.draft.as_ref().filter(|d|d.current.revision!=0).context("No changed PCM draft")?.current.clone())}else{None};
        let lease=Lease::acquire().context("Other audio work is active")?;
        let draft_lease=if action.restore(){Some(DraftLease::acquire().context("Another audio draft is active")?)}else{None};
        let overwrite=action==RecoveryAction::SaveAuto||self.confirm_checkpoint;
        if action.restore(){self.stop_playback();}
        self.recovery_notice=None;self.error=None;
        if action==RecoveryAction::SaveManual{self.confirm_checkpoint=false;}
        if !action.save()&&!action.restore(){self.confirm_delete_checkpoint=false;}
        let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ui.ctx().clone();
        std::thread::Builder::new().name("sound-draft-recovery".into()).spawn(move||{
            let result=if let Some(s)=snapshot{
                write_recovery(&path,fingerprint,&s,overwrite,&cancel).map(|_|RecoveryResult::Saved(action.automatic()))
            }else if action.restore(){
                read_recovery(&path,fingerprint,&cancel).map(RecoveryResult::Restored)
            }else{
                (||->Result<RecoveryResult>{
                    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
                    match std::fs::remove_file(&path){
                        Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.into()),
                    }
                    Ok(RecoveryResult::Deleted(action.automatic()))
                })()
            };let _=tx.send(result);drop(lease);ctx.request_repaint();
        })?;
        self.recovery=Some(RecoveryPending{rx,cancel:flag,lease:draft_lease});Ok(())
    }
    fn poll_recovery(&mut self){
        let Some(p)=&self.recovery else{return;};
        let result=match p.rx.try_recv(){Ok(r)=>r,Err(mpsc::TryRecvError::Empty)=>return,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Recovery worker stopped"))};
        let p=self.recovery.take().unwrap();
        if p.cancel.load(Ordering::Relaxed){return;}
        match result{
            Ok(RecoveryResult::Saved(auto))=>{self.recovery_notice=Some(if auto{"자동 PCM 체크포인트 저장 완료"}else{"수동 PCM 체크포인트 저장 완료"}.into());},
            Ok(RecoveryResult::Deleted(auto))=>{self.recovery_notice=Some(if auto{"자동 체크포인트 삭제 완료"}else{"수동 체크포인트 삭제 완료"}.into());},
            Ok(RecoveryResult::Restored(s))=>{
                if let Some(lease)=p.lease{
                    self.draft=Some(Draft{current:s,undo:vec![],redo:vec![],next_revision:2,_lease:lease});
                    self.sync_draft();self.recovery_notice=Some("PCM 체크포인트 복원 완료 · 이전 실행 취소 기록은 복원되지 않습니다.".into());
                }
            },
            Err(e)=>self.error=Some(format!("{e:#}")),
        }
    }
    fn range_for(&self,a:&Analysis)->(Range,bool){
        let full=Range{start:0,end:a.wave.frames};
        match self.loop_mode{
            LoopMode::Off=>(full,false),
            LoopMode::Full=>(full,true),
            LoopMode::Region=>self.region.and_then(|r|Range::new(r.start,r.end,a.wave.frames)).map(|r|(r,true)).unwrap_or((full,false)),
        }
    }
    fn seek(&mut self,seconds:f64){
        let Some(a)=&self.result else{return;};
        let (range,repeat)=self.range_for(a);
        let mut frame=time_frame(seconds,a.rate,a.wave.frames);
        // The rightmost point is the end marker while stopped; while playing use the last complete frame.
        if self.playback.is_some()&&!repeat{frame=frame.min(range.end.saturating_sub(1));}
        if repeat{frame=range.position(frame);}
        if let Some(p)=&mut self.playback{
            let paused=p.sink.is_paused();
            if let Err(e)=p.restart(frame,range,repeat,self.volume,paused){self.error=Some(format!("{e:#}"));return;}
        }
        self.position=frame as f64/a.rate as f64;
    }
    pub fn show(&mut self,ui:&mut egui::Ui,bytes:&[u8],project:&crate::core::Project,name:&str){
        self.poll();self.poll_edit();self.poll_encode();self.poll_recovery();
        if let Some(p)=&self.playback{
            self.position=p.position();
            if p.sink.empty(){
                self.position=self.result.as_ref().map(|a|a.wave.frames as f64/a.rate as f64).unwrap_or(0.);
                self.playback=None;
            }else if !p.sink.is_paused(){ui.ctx().request_repaint_after(Duration::from_millis(50));}
        }
        crate::ui_kit::toolbar_frame().show(ui,|ui|{
        ui.label(egui::RichText::new("🔊  OGG 사운드 미리보기").strong().color(crate::ui_kit::TEXT));
        ui.weak(format!("원본 OGG · {} bytes · PCM 초안은 별도 관리",bytes.len()));
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(!self.busy()&&self.draft.is_none()&&self.playback.is_none()&&bytes.len()<=MAX_INPUT,crate::ui_kit::Action::secondary("파형 분석").icon("🔊").small()).clicked(){self.start(bytes,ui.ctx(),false,false);}
            if let Some(p)=&self.pending{
                ui.spinner();
                if ui.button(if p.playback{"재생 준비 취소"}else if p.editing.is_some(){"편집 준비 취소"}else{"분석 취소"}).clicked(){p.cancel.store(true,Ordering::Relaxed);}
            }
        });
        ui.horizontal_wrapped(|ui|{
            if let Some(p)=&self.playback{
                if ui.add(crate::ui_kit::Action::primary(if p.sink.is_paused(){"재개"}else{"일시정지"}).small()).clicked(){
                    if p.sink.is_paused(){p.sink.play();}else{p.sink.pause();}
                    ui.ctx().request_repaint();
                }
            }else if ui.add_enabled(!self.busy()&&bytes.len()<=MAX_INPUT,crate::ui_kit::Action::primary("재생").icon("▶").small()).clicked(){if self.draft.is_some(){self.play_draft();}else{self.start(bytes,ui.ctx(),true,false);}}
            if ui.add_enabled(self.playback.is_some()||self.pending.as_ref().is_some_and(|p|p.playback),crate::ui_kit::Action::ghost("정지").icon("■").small()).clicked(){self.stop_playback();}
            if ui.add(egui::Slider::new(&mut self.volume,0..=100).text("볼륨 %")).changed(){
                if let Some(p)=&self.playback{p.sink.set_volume(volume_gain(self.volume));}
            }
        });
        });
        if self.busy(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if let Some(p)=&self.edit_pending{ui.horizontal(|ui|{ui.spinner();ui.label("PCM 편집 중");if ui.button("취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}});}
        if bytes.len()>MAX_INPUT{ui.weak("32 MiB 초과 파일은 분석하지 않습니다. 파일 교체/내보내기는 유지됩니다.");}
        if let Some(p)=&self.encode_pending{ui.horizontal(|ui|{ui.spinner();ui.label("OGG 인코딩 및 재검증 중");if ui.button("인코딩 취소").clicked(){p.cancel.store(true,Ordering::Relaxed);}});}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let mut seek_request=None;
        let mut loop_changed=false;
        let mut apply_selection=false;
        let mut edit_request=None;
        // Snapshot worker state before borrowing the analysis for UI rendering.
        let busy=self.busy();
        if let Some(a)=&self.result{
            let duration=a.wave.frames as f64/a.rate as f64;
            ui.label(format!("Vorbis · {} Hz · {} 채널 · {:.3}초 · {} PCM 프레임",a.rate,a.wave.channels,duration,a.wave.frames));
            ui.label(format!("재생 위치 {:.2} / {:.2}초",self.position.clamp(0.,duration),duration));
            ui.weak(format!("피크 {:.1}% · 파형 버킷 {}개",a.wave.peak as f64/32768.*100.,a.wave.bins.len()));
            let mut mode=self.loop_mode;
            let mut region=self.region.unwrap_or(Range{start:0,end:a.wave.frames});
            let old=region;
            ui.add_enabled_ui(!busy,|ui|{
                ui.horizontal_wrapped(|ui|{
                    ui.selectable_value(&mut mode,LoopMode::Off,"반복 끔");
                    ui.selectable_value(&mut mode,LoopMode::Full,"전체 반복");
                    ui.selectable_value(&mut mode,LoopMode::Region,"A-B 반복");
                });
                if mode==LoopMode::Region{
                    let mut start=region.start as f64/a.rate as f64;
                    let mut end=region.end as f64/a.rate as f64;
                    ui.horizontal_wrapped(|ui|{
                        ui.add(egui::DragValue::new(&mut start).range(0.0..=duration).speed(0.01).prefix("A ").suffix("s"));
                        ui.add(egui::DragValue::new(&mut end).range(0.0..=duration).speed(0.01).prefix("B ").suffix("s"));
                        if ui.button("현재 위치 → A").clicked(){start=self.position;}
                        if ui.button("현재 위치 → B").clicked(){end=self.position;}
                    });
                    if let Some(valid)=Range::new(time_frame(start,a.rate,a.wave.frames),time_frame(end,a.rate,a.wave.frames),a.wave.frames){region=valid;}
                    else{ui.colored_label(Color32::YELLOW,"A는 B보다 앞서야 합니다.");}
                }
                let mut pos=self.position.clamp(0.,duration);
                if ui.add(egui::Slider::new(&mut pos,0.0..=duration).text("탐색 (초)")).changed(){seek_request=Some(pos);}
            });
            if mode!=self.loop_mode||region!=old{
                self.loop_mode=mode;self.region=Some(region);loop_changed=true;
            }
            let total=a.wave.frames;let bucket=a.wave.span;
            let mut zoom=self.view.zoom;
            ui.horizontal_wrapped(|ui|{
                ui.label("파형 보기");
                if ui.add(egui::Slider::new(&mut zoom,1..=32).suffix("×")).changed(){self.view.set_zoom(zoom,total,bucket);self.drag_anchor=None;}
                if ui.button("전체 보기").clicked(){self.view=WaveView::default();self.drag_anchor=None;}
                if ui.button("재생 위치 중심").clicked(){
                    let width=self.view.width(total,bucket);
                    self.view.start=time_frame(self.position,a.rate,total).saturating_sub(width/2).min(total-width);
                    self.drag_anchor=None;
                }
            });
            let width=self.view.width(total,bucket);
            if total>width{
                let mut start=self.view.range(total,bucket).start as f64/a.rate as f64;
                if ui.add(egui::Slider::new(&mut start,0.0..=(total-width)as f64/a.rate as f64).text("가로 이동 (초)")).changed(){
                    self.view.start=time_frame(start,a.rate,total).min(total-width);self.drag_anchor=None;
                }
            }
            let view=self.view.range(total,bucket);
            ui.weak(format!("표시 {:.3}–{:.3}초 · 파형 해상도 {:.3}초/버킷",view.start as f64/a.rate as f64,view.end as f64/a.rate as f64,bucket as f64/a.rate as f64));
            ui.horizontal_wrapped(|ui|{
                if let Some(r)=self.selected{
                    ui.label(format!("선택 {:.3}–{:.3}초 ({:.3}초)",r.start as f64/a.rate as f64,r.end as f64/a.rate as f64,(r.end-r.start)as f64/a.rate as f64));
                }else{ui.weak("드래그하여 편집 구간 선택");}
                if ui.add_enabled(self.selected.is_some()&&!busy,egui::Button::new("선택 구간 반복")).clicked(){apply_selection=true;}
                if ui.add_enabled(!busy&&self.selected.is_some(),egui::Button::new("선택 해제")).clicked(){self.selected=None;self.drag_anchor=None;}
                if ui.add_enabled(!busy,egui::Button::new("전체 선택")).clicked(){self.selected=Range::new(0,total,total);}
            });
            for ch in 0..a.wave.channels{
                ui.label(format!("채널 {}",ch+1));
                let (rect,response)=ui.allocate_exact_size(Vec2::new(ui.available_width().max(1.),60.),egui::Sense::click_and_drag());
                let to_frame=|pos:Pos2|fraction_frame(view,((pos.x-rect.left())/rect.width())as f64);
                if !busy{
                    if response.drag_started(){
                        let origin=ui.ctx().input(|i|i.pointer.press_origin()).or_else(||response.interact_pointer_pos());
                        if let Some(pos)=origin{self.drag_anchor=Some((ch,to_frame(pos)));self.selected=None;}
                    }
                    if response.dragged()||response.drag_stopped(){
                        if let (Some((channel,anchor)),Some(pos))=(self.drag_anchor,response.interact_pointer_pos()){
                            if channel==ch{self.selected=selection(anchor,to_frame(pos),total);}
                        }
                    }
                    if response.drag_stopped()&&self.drag_anchor.is_some_and(|(channel,_)|channel==ch){self.drag_anchor=None;}
                    if response.clicked(){if let Some(pos)=response.interact_pointer_pos(){seek_request=Some(to_frame(pos)as f64/a.rate as f64);}}
                }
                let painter=ui.painter_at(rect);
                painter.rect_filled(rect,3.,ui.visuals().extreme_bg_color);
                if self.loop_mode==LoopMode::Region{
                    let r=self.region.unwrap_or(Range{start:0,end:a.wave.frames});
                    paint_range(&painter,rect,view,r,Color32::from_rgba_unmultiplied(90,180,100,40));
                }
                if let Some(r)=self.selected{paint_range(&painter,rect,view,r,Color32::from_rgba_unmultiplied(80,145,245,65));}
                let mid=rect.center().y;let half=rect.height()*0.46;
                painter.line_segment([Pos2::new(rect.left(),mid),Pos2::new(rect.right(),mid)],Stroke::new(1.,ui.visuals().weak_text_color()));
                // Aggregate bins by display column instead of drawing thousands of overlapping lines.
                let visible=view.end-view.start;
                let cols=(rect.width().ceil()as usize).clamp(1,MAX_BINS).min(visible.div_ceil(bucket).max(1)as usize);
                for x in 0..cols{
                    let start=view.start+x as u64*visible/cols as u64;
                    let end=view.start+(x+1)as u64*visible/cols as u64;
                    let peak=a.wave.envelope(Range{start,end},ch);
                    let px=rect.left()+(x as f32+0.5)*rect.width()/cols as f32;
                    let y1=mid-peak.high as f32/32768.*half;let y2=mid-peak.low as f32/32768.*half;
                    painter.line_segment([Pos2::new(px,y1),Pos2::new(px,y2)],Stroke::new(1.,Color32::from_rgb(85,170,220)));
                }
                let frame=time_frame(self.position,a.rate,total);
                if frame>=view.start&&frame<=view.end{
                    let play_x=frame_x(rect,view,frame);
                    painter.line_segment([Pos2::new(play_x,rect.top()),Pos2::new(play_x,rect.bottom())],Stroke::new(1.5,Color32::from_rgb(255,190,80)));
                }
                if let Some(pos)=ui.ctx().pointer_hover_pos().filter(|p|rect.contains(*p)){
                    let t=((pos.x-rect.left())/rect.width()).clamp(0.,1.);
                    let x=rect.left()+rect.width()*t;
                    painter.line_segment([Pos2::new(x,rect.top()),Pos2::new(x,rect.bottom())],Stroke::new(1.,Color32::WHITE));
                    painter.text(Pos2::new(x.min(rect.right()-45.).max(rect.left()),rect.top()+2.),egui::Align2::LEFT_TOP,format!("{:.3}s",fraction_frame(view,t as f64)as f64/a.rate as f64),egui::FontId::monospace(10.),ui.visuals().text_color());
                }
            }
            ui.horizontal(|ui|{ui.weak(format!("{:.3}초",view.start as f64/a.rate as f64));ui.allocate_space(Vec2::new((ui.available_width()-90.).max(0.),0.));ui.weak(format!("{:.3}초",view.end as f64/a.rate as f64));});
        }
        if apply_selection{
            if let Some(r)=self.selected{self.region=Some(r);self.loop_mode=LoopMode::Region;loop_changed=true;}
        }
        if let Some(pos)=seek_request{self.seek(pos);}else if loop_changed{self.seek(self.position);}
        ui.separator();
        ui.strong("오디오 편집 (PCM 초안)");
        if self.draft.is_none(){
            if ui.add_enabled(!self.busy()&&bytes.len()<=MAX_INPUT,crate::ui_kit::Action::secondary("편집 시작 · 모노/스테레오").icon("✏").small()).clicked(){self.start(bytes,ui.ctx(),false,true);}
        }else{
            ui.weak("편집 초안은 저장에 성공할 때까지 유지됩니다. OGG 인코딩은 손실 압축이며 원본 태그는 유지되지 않습니다.");
            let (undo,redo)=self.draft.as_ref().map(|d|(!d.undo.is_empty(),!d.redo.is_empty())).unwrap_or_default();
            let mut history=0i32;
            ui.add_enabled_ui(!self.busy(),|ui|{
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(undo,egui::Button::new("실행 취소")).clicked(){history=-1;}
                    if ui.add_enabled(redo,egui::Button::new("다시 실행")).clicked(){history=1;}
                    ui.checkbox(&mut self.confirm_discard,"초안 폐기 확인");
                    if ui.add_enabled(self.confirm_discard,egui::Button::new("초안 폐기")).clicked(){history=2;}
                });
                ui.add_enabled_ui(self.selected.is_some(),|ui|{
                    ui.horizontal_wrapped(|ui|{
                        for (label,op) in [("선택만 남기기",Edit::Keep),("선택 삭제",Edit::Delete),("무음",Edit::Silence),("정규화 (95%)",Edit::Normalize),("페이드 인",Edit::FadeIn),("페이드 아웃",Edit::FadeOut)]{
                            if ui.button(label).clicked(){edit_request=Some(op);}
                        }
                    });
                    ui.horizontal_wrapped(|ui|{
                        ui.add(egui::Slider::new(&mut self.gain,0..=400).text("증폭 %"));
                        if ui.button("증폭 적용").clicked(){edit_request=Some(Edit::Gain(self.gain));}
                    });
                });
            });
            if history==2{self.reset_edit_view();self.draft=None;self.result=None;self.encoded=None;self.confirm_discard=false;self.confirm_encode=false;self.auto_checkpoint.reset();}
            else if history!=0{
                if let Some(d)=&mut self.draft{if history<0{d.undo();}else{d.redo();}}
                self.sync_draft();
            }else if let Some(op)=edit_request{self.edit(op,ui.ctx());}
            if self.draft.is_some(){
                ui.separator();ui.strong("OGG 인코딩 / 저장");
                let dirty=self.draft.as_ref().is_some_and(|d|d.current.revision!=0);
                let busy=self.busy();let mut encode=false;
                ui.add_enabled_ui(!busy&&dirty,|ui|{
                    if ui.add(egui::Slider::new(&mut self.quality,0..=10).text("Vorbis VBR 품질")).changed(){self.encoded=None;self.confirm_encode=false;}
                    ui.checkbox(&mut self.confirm_encode,"손실 압축 및 원본 태그 제외 확인");
                    if ui.add_enabled(self.confirm_encode,egui::Button::new("OGG 인코딩 및 검증")).clicked(){encode=true;}
                });
                if encode{self.encode_draft(ui.ctx());}
                if let Some(e)=&self.encoded{
                    ui.label(format!("검증 완료 · {} bytes · {} Hz · {} 채널 · {} 프레임",e.bytes.len(),e.analysis.rate,e.analysis.wave.channels,e.analysis.wave.frames));
                    ui.strong("Ctrl+S 또는 상단 저장 버튼으로 프로젝트에 반영하세요.");
                }
            }
        }
        ui.separator();ui.strong("PCM 복구 체크포인트");
        ui.weak("수동/자동 복구본은 별도 저장됩니다. 리소스팩에는 포함되지 않습니다.");
        if bytes.len()<=MAX_INPUT{
            let fingerprint=*self.source_fingerprint.get_or_insert_with(||source_hash(bytes));
            let mut action=None;
            let busy=self.busy();let has_draft=self.draft.is_some();let revision=self.draft.as_ref().map(|d|d.current.revision);
            let dirty=revision.is_some_and(|r|r!=0);
            ui.add_enabled_ui(!busy,|ui|{
                ui.horizontal_wrapped(|ui|{
                    if ui.add_enabled(dirty,egui::Button::new("수동 저장")).clicked(){action=Some(RecoveryAction::SaveManual);}
                    if ui.add_enabled(!has_draft,egui::Button::new("수동 복원")).clicked(){action=Some(RecoveryAction::RestoreManual);}
                    if ui.add_enabled(!has_draft,egui::Button::new("자동 복원")).clicked(){action=Some(RecoveryAction::RestoreAuto);}
                    ui.checkbox(&mut self.confirm_checkpoint,"수동 복구본 덮어쓰기 허용");
                });
                if ui.checkbox(&mut self.auto_checkpoint.enabled,"이 탭 자동 체크포인트 (5초 후, 기존 자동 복구본 교체)").changed(){self.auto_checkpoint.reset();}
                crate::ui_kit::section(ui,"복구본 정리","▷","복구본 정리",false,|ui|{
                    ui.checkbox(&mut self.confirm_delete_checkpoint,"현재 원본에 연결된 복구본 삭제 확인");
                    ui.horizontal_wrapped(|ui|{
                        if ui.add_enabled(self.confirm_delete_checkpoint,egui::Button::new("수동 복구본 삭제")).clicked(){action=Some(RecoveryAction::DeleteManual);}
                        if ui.add_enabled(self.confirm_delete_checkpoint,egui::Button::new("자동 복구본 삭제")).clicked(){action=Some(RecoveryAction::DeleteAuto);self.auto_checkpoint.enabled=false;self.auto_checkpoint.reset();}
                    });
                });
            });
            let due=self.auto_checkpoint.observe(revision,Instant::now());
            if action.is_none()&&!busy&&due&&!WORKER.load(Ordering::Acquire){action=Some(RecoveryAction::SaveAuto);}
            if let Some(action)=action{
                if action==RecoveryAction::SaveAuto{self.auto_checkpoint.attempted=true;}
                if let Err(e)=self.start_recovery(ui,project,name,bytes,action){self.error=Some(format!("{e:#}"));}
            }
            if self.auto_checkpoint.enabled&&dirty&&!self.auto_checkpoint.attempted{ui.ctx().request_repaint_after(Duration::from_millis(250));}
            if let Some(n)=&self.recovery_notice{ui.label(n);}
            if self.recovery.is_some(){ui.spinner();ui.label("체크포인트 처리 중");}
            ui.weak(format!("원본 식별자 {:02x}{:02x}{:02x}{:02x} · 자동 저장은 활성 탭에서만 동작",fingerprint[0],fingerprint[1],fingerprint[2],fingerprint[3]));
        }
        ui.weak("클릭: 탐색 · 드래그: 구간 선택 · 편집 후 파형 재분석 · 저장 전 원본 OGG 유지");
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn stereo_peaks_and_duration_are_independent(){
        let mut w=Wave::new(2).unwrap();let c=AtomicBool::new(false);
        w.push(&[-32768,10,100,-200],&c).unwrap();let w=w.finish();
        assert_eq!(w.frames,2);assert_eq!(w.peak,32768);
        assert_eq!(w.bins[0][0],Peak{low:-32768,high:100});assert_eq!(w.bins[0][1],Peak{low:-200,high:10});
    }
    #[test]fn compaction_preserves_extrema_and_partial_tail(){
        let mut w=Wave::new(1).unwrap();let c=AtomicBool::new(false);
        let mut p=vec![0i16;128*MAX_BINS+1];p[0]=-12345;p[128]=23456;*p.last_mut().unwrap()=-77;
        w.push(&p,&c).unwrap();let w=w.finish();assert_eq!(w.span,256);assert_eq!(w.bins.len(),MAX_BINS/2+1);
        assert_eq!(w.bins[0][0],Peak{low:-12345,high:23456});assert_eq!(w.bins.last().unwrap()[0].low,-77);
    }
    #[test]fn invalid_and_cancelled_inputs_are_rejected(){
        assert!(Wave::new(0).is_err());assert!(Wave::new(9).is_err());let mut w=Wave::new(2).unwrap();
        assert!(w.push(&[1],&AtomicBool::new(false)).is_err());
        assert!(w.push(&[1,2],&AtomicBool::new(true)).is_err());
        assert!(analyze(vec![1,2,3],&AtomicBool::new(false)).is_err());
        assert!(analyze(vec![],&AtomicBool::new(true)).is_err());
    }
    #[test]fn playback_volume_is_bounded_and_conservative(){
        assert_eq!(volume_gain(0),0.);assert_eq!(volume_gain(50),0.5);assert_eq!(volume_gain(100),1.);assert_eq!(volume_gain(u32::MAX),1.);
        let p=Preview::default();assert_eq!(p.volume,50);assert!(p.playback.is_none());
    }
    #[test]fn stop_cancels_pending_playback_but_not_analysis(){
        let mut p=Preview::default();let (_tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));
        p.pending=Some(Pending{rx,cancel:flag.clone(),playback:true,editing:None});p.position=1.;
        p.stop_playback();assert!(flag.load(Ordering::Relaxed));assert_eq!(p.position,0.);
        let (_tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));
        p.pending=Some(Pending{rx,cancel:flag.clone(),playback:false,editing:None});p.stop_playback();assert!(!flag.load(Ordering::Relaxed));
    }
    #[test]fn finite_clip_keeps_interleaved_alignment(){
        let pcm=Arc::new(vec![10,11,20,21,30,31,40,41]);
        let clip=ClipSource::new(pcm.clone(),2,100,2,Range{start:1,end:4},false).unwrap();
        assert_eq!(clip.collect::<Vec<_>>(),vec![30,31,40,41]);assert_eq!(Arc::strong_count(&pcm),1);
    }
    #[test]fn repeat_clip_wraps_to_a_without_copying_pcm(){
        let pcm=Arc::new(vec![10,11,20,21,30,31,40,41]);
        let clip=ClipSource::new(pcm.clone(),2,100,2,Range{start:1,end:3},true).unwrap();
        assert_eq!(clip.take(8).collect::<Vec<_>>(),vec![30,31,20,21,30,31,20,21]);
        assert_eq!(Arc::strong_count(&pcm),1);
    }
    #[test]fn clip_bounds_and_seek_are_checked(){
        assert_eq!(Range::new(4,9,6),Some(Range{start:4,end:6}));
        assert!(Range::new(6,7,6).is_none());assert!(Range::new(3,2,6).is_none());
        assert_eq!(time_frame(0.15,100,100),15);assert_eq!(time_frame(f64::NAN,100,100),0);
        assert_eq!(time_frame(9.,100,100),100);
        let pcm=Arc::new(vec![1,2]);assert!(ClipSource::new(pcm,2,100,0,Range{start:0,end:2},true).is_err());
    }
    #[test]fn view_zoom_pan_and_short_clips_stay_bounded(){
        let mut v=WaveView::default();assert_eq!(v.range(10000,128),Range{start:0,end:10000});
        v.set_zoom(32,10000,128);assert_eq!(v.range(10000,128),Range{start:4488,end:5512});
        v.start=u64::MAX;assert_eq!(v.range(10000,128),Range{start:8976,end:10000});
        assert_eq!(v.range(9,128),Range{start:0,end:9});
        v.set_zoom(0,10000,128);assert_eq!(v.range(10000,128),Range{start:0,end:10000});
    }
    #[test]fn frame_coordinates_and_reverse_selection_are_exact(){
        let r=Range{start:200,end:600};
        assert_eq!(fraction_frame(r,0.25),300);assert_eq!(fraction_frame(r,-1.),200);assert_eq!(fraction_frame(r,2.),600);
        assert_eq!(selection(550,300,1000),Some(Range{start:300,end:550}));assert!(selection(300,300,1000).is_none());
        assert_eq!(selection(2000,500,1000),Some(Range{start:500,end:1000}));
    }
    #[test]fn zoom_envelope_uses_actual_bucket_span_and_partial_tail(){
        let mut w=Wave::new(1).unwrap();let mut pcm=vec![0;257];pcm[0]=-200;pcm[128]=300;pcm[256]=900;
        w.push(&pcm,&AtomicBool::new(false)).unwrap();let w=w.finish();
        assert_eq!(w.envelope(Range{start:128,end:256},0),Peak{low:0,high:300});
        assert_eq!(w.envelope(Range{start:256,end:257},0),Peak{low:0,high:900});
        assert_eq!(w.envelope(Range{start:127,end:129},0),Peak{low:-200,high:300});
    }
    fn fixture()->Snapshot{
        let pcm=vec![1000,-1000,2000,-2000,3000,-3000,4000,-4000];
        let mut wave=Wave::new(2).unwrap();wave.push(&pcm,&AtomicBool::new(false)).unwrap();
        Snapshot{pcm:Arc::new(pcm),analysis:Analysis{rate:100,wave:wave.finish()},revision:0}
    }
    #[test]fn edit_keep_delete_and_silence_preserve_channels(){
        let s=fixture();let c=AtomicBool::new(false);let r=Range{start:1,end:3};
        let keep=transform(&s,r,Edit::Keep,&c).unwrap().unwrap();assert_eq!(&*keep.pcm,&[2000,-2000,3000,-3000]);assert_eq!(keep.analysis.wave.frames,2);
        let del=transform(&s,r,Edit::Delete,&c).unwrap().unwrap();assert_eq!(&*del.pcm,&[1000,-1000,4000,-4000]);
        let silence=transform(&s,r,Edit::Silence,&c).unwrap().unwrap();assert_eq!(&*silence.pcm,&[1000,-1000,0,0,0,0,4000,-4000]);
        assert_eq!(&*s.pcm,&[1000,-1000,2000,-2000,3000,-3000,4000,-4000]);
    }
    #[test]fn edit_fades_and_normalization_are_frame_aligned(){
        let s=fixture();let c=AtomicBool::new(false);let r=Range{start:0,end:4};
        let f=transform(&s,r,Edit::FadeIn,&c).unwrap().unwrap();assert_eq!(&f.pcm[..2],&[0,0]);assert_eq!(&f.pcm[6..],&[4000,-4000]);
        let f=transform(&s,r,Edit::FadeOut,&c).unwrap().unwrap();assert_eq!(&f.pcm[..2],&[1000,-1000]);assert_eq!(&f.pcm[6..],&[0,0]);
        let n=transform(&s,r,Edit::Normalize,&c).unwrap().unwrap();assert_eq!(n.analysis.wave.peak,31129);
        assert!(transform(&s,r,Edit::Gain(100),&c).unwrap().is_none());
    }
    #[test]fn edit_rejects_empty_invalid_and_cancelled(){
        let s=fixture();let c=AtomicBool::new(false);
        assert!(transform(&s,Range{start:0,end:4},Edit::Delete,&c).is_err());
        assert!(transform(&s,Range{start:2,end:9},Edit::Keep,&c).is_err());
        assert!(transform(&s,Range{start:1,end:2},Edit::Gain(200),&AtomicBool::new(true)).is_err());
    }
    #[test]fn draft_history_restores_clean_revision(){
        let s=fixture();let lease=DraftLease::acquire().expect("exclusive draft fixture");let mut d=Draft{current:s.clone(),undo:vec![],redo:vec![],next_revision:1,_lease:lease};
        let edited=transform(&s,Range{start:1,end:2},Edit::Silence,&AtomicBool::new(false)).unwrap().unwrap();
        d.apply(edited);assert_ne!(d.current.revision,0);assert!(d.undo());assert_eq!(d.current.revision,0);assert!(d.redo());assert_ne!(d.current.revision,0);
        for _ in 0..12{d.apply(s.clone());}assert!(d.undo.len()<=HISTORY_COUNT);assert!(d.redo.is_empty());
    }
    #[test]fn vorbis_round_trip_validates_real_stream(){
        let rate=44100;let frames=8192;let mut pcm=Vec::new();
        for i in 0..frames{let t=i as f64/rate as f64;pcm.push((12000.*(t*440.*std::f64::consts::TAU).sin())as i16);pcm.push((8000.*(t*660.*std::f64::consts::TAU).sin())as i16);}
        let mut wave=Wave::new(2).unwrap();wave.push(&pcm,&AtomicBool::new(false)).unwrap();
        let s=Snapshot{pcm:Arc::new(pcm),analysis:Analysis{rate,wave:wave.finish()},revision:1};
        let e=encode_snapshot(&s,5,&AtomicBool::new(false)).unwrap();
        assert!(e.bytes.starts_with(b"OggS"));assert_eq!(e.analysis.wave.frames,frames);assert_eq!(e.analysis.wave.channels,2);assert_eq!(e.analysis.rate,rate);assert!(e.analysis.wave.peak>1000);
    }
    #[test]fn ogg_round_trip_odd_mono_and_multi_page_stereo(){
        for (ch,frames) in [(1usize,511u64),(2,132301)]{
            let rate=44100;let mut pcm=Vec::new();
            for i in 0..frames{for c in 0..ch{
                let t=i as f64/rate as f64;
                pcm.push((12000.*(t*(440.+c as f64*220.)*std::f64::consts::TAU).sin())as i16);
            }}
            let mut wave=Wave::new(ch).unwrap();wave.push(&pcm,&AtomicBool::new(false)).unwrap();
            let snapshot=Snapshot{pcm:Arc::new(pcm),analysis:Analysis{rate,wave:wave.finish()},revision:1};
            let cancel=AtomicBool::new(false);
            let e=encode_snapshot(&snapshot,5,&cancel).unwrap();
            let timeline=ogg_timeline(&e.bytes,&cancel).unwrap();assert_eq!(timeline.end,frames);
            if ch==1{assert_eq!(timeline.audio_pages,1);}else{assert!(timeline.audio_pages>1);}
            let (a,decoded)=decode(e.bytes.clone(),&cancel,true).unwrap();
            assert_eq!(a.wave.frames,frames);assert_eq!(decoded.len()as u64,frames*ch as u64);
            assert!(ogg_timeline(&e.bytes[..e.bytes.len()-1],&cancel).is_err());
            let mut trailing=e.bytes;trailing.push(0);assert!(ogg_timeline(&trailing,&cancel).is_err());
        }
    }
    #[test]fn encoding_invalid_quality_and_cancelled_are_rejected(){
        let s=fixture();assert!(encode_snapshot(&s,11,&AtomicBool::new(false)).is_err());
        assert!(encode_snapshot(&s,5,&AtomicBool::new(true)).is_err());
        let mut sink=BoundedOgg(vec![0;MAX_INPUT]);assert!(std::io::Write::write(&mut sink,&[1]).is_err());assert_eq!(sink.0.len(),MAX_INPUT);
    }
    #[test]fn auto_checkpoint_debounces_and_never_repeats_same_revision(){
        let t=Instant::now();let mut a=AutoCheckpoint::default();
        assert!(!a.observe(Some(1),t));a.enabled=true;
        assert!(!a.observe(Some(1),t));assert!(!a.observe(Some(1),t+Duration::from_secs(4)));
        assert!(a.observe(Some(1),t+AUTO_DELAY));a.attempted=true;
        assert!(!a.observe(Some(1),t+Duration::from_secs(20)));
        assert!(!a.observe(Some(2),t+Duration::from_secs(20)));
        assert!(a.observe(Some(2),t+Duration::from_secs(25)));
        assert!(!a.observe(Some(0),t+Duration::from_secs(26)));
        assert!(!a.observe(Some(1),t+Duration::from_secs(27)));
        assert!(RecoveryAction::SaveAuto.automatic());assert!(!RecoveryAction::SaveManual.automatic());
    }
    #[test]fn recovery_round_trip_source_and_checksum_guards(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("draft.pcm");let source=source_hash(b"source");let c=AtomicBool::new(false);let s=fixture();
        write_recovery(&path,source,&s,false,&c).unwrap();
        let restored=read_recovery(&path,source,&c).unwrap();assert_eq!(*restored.pcm,*s.pcm);assert_eq!(restored.analysis.rate,s.analysis.rate);assert_eq!(restored.analysis.wave.frames,s.analysis.wave.frames);assert_eq!(restored.revision,1);
        assert!(read_recovery(&path,source_hash(b"other"),&c).is_err());assert!(write_recovery(&path,source,&s,false,&c).is_err());
        let mut b=std::fs::read(&path).unwrap();b[RECOVERY_HEADER]^=1;std::fs::write(&path,b).unwrap();
        assert!(read_recovery(&path,source,&c).is_err());write_recovery(&path,source,&s,true,&c).unwrap();assert!(read_recovery(&path,source,&c).is_ok());
        assert!(read_recovery(&path,source,&AtomicBool::new(true)).is_err());
    }
    #[test]fn recovery_rejects_truncation_and_empty_or_oversized_headers(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("draft.pcm");let source=source_hash(b"source");let c=AtomicBool::new(false);
        write_recovery(&path,source,&fixture(),false,&c).unwrap();
        let b=std::fs::read(&path).unwrap();std::fs::write(&path,&b[..b.len()-1]).unwrap();assert!(read_recovery(&path,source,&c).is_err());
        let mut b=b;b[34..42].copy_from_slice(&u64::MAX.to_le_bytes());std::fs::write(&path,b).unwrap();assert!(read_recovery(&path,source,&c).is_err());
    }
    #[test]fn sample_budget_checks_before_mutation(){
        let mut w=Wave::new(2).unwrap();w.frames=MAX_SAMPLES/2;
        assert!(w.push(&[1,2],&AtomicBool::new(false)).is_err());assert_eq!(w.frames,MAX_SAMPLES/2);
    }
}
