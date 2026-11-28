//! Bounded Ogg Vorbis inspection and explicit audio playback.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Pos2,Stroke,Vec2};
use rodio::{OutputStream,OutputStreamHandle,Sink,Source};
use lewton::inside_ogg::OggStreamReader;
use std::{io::Cursor,sync::{Arc,mpsc,atomic::{AtomicBool,Ordering}},time::Duration};
const MAX_INPUT:usize=32*1024*1024;
const MAX_SAMPLES:u64=24_000_000;
const MAX_PACKETS:usize=1_000_000;
const MAX_BINS:usize=2048;
const MAX_CHANNELS:usize=8;
static WORKER:AtomicBool=AtomicBool::new(false);
struct Lease;
impl Lease{
    fn acquire()->Option<Self>{WORKER.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)}
}
impl Drop for Lease{fn drop(&mut self){WORKER.store(false,Ordering::Release);}}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
struct Peak{low:i16,high:i16}
impl Peak{
    fn add(&mut self,v:i16){self.low=self.low.min(v);self.high=self.high.max(v);}
    fn merge(self,b:Self)->Self{Self{low:self.low.min(b.low),high:self.high.max(b.high)}}
}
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
struct Analysis{rate:u32,wave:Wave}
#[cfg(test)]
fn analyze(bytes:Vec<u8>,cancel:&AtomicBool)->Result<Analysis>{
    decode(bytes,cancel,false).map(|(a,_)|a)
}
fn decode(bytes:Vec<u8>,cancel:&AtomicBool,playback:bool)->Result<(Analysis,Vec<i16>)>{
    if bytes.len()>MAX_INPUT{bail!("OGG exceeds 32 MiB analysis limit");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let mut reader=OggStreamReader::new(Cursor::new(bytes)).context("Invalid or unsupported Ogg Vorbis header")?;
    let rate=reader.ident_hdr.audio_sample_rate;
    let channels=reader.ident_hdr.audio_channels as usize;
    if !(1..=192_000).contains(&rate){bail!("Unsupported sample rate");}
    if playback&&channels>2{bail!("Playback supports mono/stereo only; multichannel waveform analysis is available");}
    let serial=reader.stream_serial();
    let mut wave=Wave::new(channels)?;
    let mut pcm=Vec::new();
    for _ in 0..MAX_PACKETS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let packet=reader.read_dec_packet_itl().context("Vorbis packet decode failed")?;
        if reader.stream_serial()!=serial{bail!("Chained Vorbis streams are not supported");}
        let Some(packet)=packet else{
            if wave.frames==0{bail!("No audio samples");}
            return Ok((Analysis{rate,wave:wave.finish()},pcm));
        };
        wave.push(&packet,cancel)?;
        if playback{pcm.try_reserve_exact(packet.len()).context("PCM allocation failed")?;pcm.extend_from_slice(&packet);}
    }
    bail!("OGG packet limit exceeded")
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
    fn new(a:&Analysis,pcm:Vec<i16>,volume:u32,start:u64,range:Range,repeat:bool)->Result<Self>{
        let channels=a.wave.channels as u16;
        if !(1..=2).contains(&channels)||pcm.is_empty()||pcm.len()as u64!=a.wave.frames*channels as u64{bail!("Invalid playback PCM");}
        let (stream,handle)=OutputStream::try_default().context("No usable default audio output device")?;
        let sink=Sink::try_new(&handle).context("Cannot create audio output")?;
        let mut p=Self{sink,handle,_stream:stream,pcm:Arc::new(pcm),channels,rate:a.rate,range,repeat,origin:0};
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
type DecodeResult=Result<(Analysis,Vec<i16>)>;
struct Pending{rx:mpsc::Receiver<DecodeResult>,cancel:Arc<AtomicBool>,playback:bool}
pub struct Preview{
    result:Option<Analysis>,error:Option<String>,pending:Option<Pending>,
    playback:Option<Playback>,volume:u32,position:f64,loop_mode:LoopMode,region:Option<Range>,
    view:WaveView,selected:Option<Range>,drag_anchor:Option<(usize,u64)>,
}
impl Default for Preview{
    fn default()->Self{Self{result:None,error:None,pending:None,playback:None,volume:50,position:0.,loop_mode:LoopMode::Off,region:None,view:Default::default(),selected:None,drag_anchor:None}}
}
impl Drop for Preview{fn drop(&mut self){if let Some(p)=&self.pending{p.cancel.store(true,Ordering::Relaxed);}self.stop_playback();}}
impl Preview{
    pub fn stop_playback(&mut self){
        self.playback=None;self.position=0.;self.drag_anchor=None;
        if let Some(p)=&self.pending{if p.playback{p.cancel.store(true,Ordering::Relaxed);}}
    }
    fn start(&mut self,bytes:&[u8],ctx:&egui::Context,playback:bool){
        if self.pending.is_some(){return;}
        if bytes.len()>MAX_INPUT{self.error=Some("OGG 분석 한도: 32 MiB".into());return;}
        let Some(lease)=Lease::acquire()else{self.error=Some("다른 사운드 분석이 진행 중입니다. 완료 후 다시 시도하세요.".into());return;};
        let position=self.position;
        self.stop_playback();self.position=position;
        let bytes=bytes.to_vec();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ctx.clone();
        let result=std::thread::Builder::new().name("vorbis-analysis".into()).spawn(move||{
            let result=decode(bytes,&cancel,playback);drop(lease);let _=tx.send(result);ctx.request_repaint();
        });
        match result{Ok(_)=>{self.pending=Some(Pending{rx,cancel:flag,playback});self.error=None;if !playback{self.result=None;}},Err(e)=>self.error=Some(e.to_string())}
    }
    fn poll(&mut self){
        let Some(p)=self.pending.as_ref()else{return;};
        let result=match p.rx.try_recv(){
            Ok(r)=>r,Err(mpsc::TryRecvError::Disconnected)=>Err(anyhow::anyhow!("Audio analysis worker stopped")),Err(mpsc::TryRecvError::Empty)=>return,
        };
        let cancelled=p.cancel.load(Ordering::Relaxed);let play=p.playback;
        self.pending=None;
        if cancelled{return;}
        match result{
            Ok((a,pcm))=>{
                self.error=None;
                if play{
                    let (range,repeat)=self.range_for(&a);
                    let start=time_frame(self.position,a.rate,a.wave.frames);
                    match Playback::new(&a,pcm,self.volume,start,range,repeat){Ok(p)=>{self.position=p.position();self.playback=Some(p);},Err(e)=>self.error=Some(format!("{e:#}"))}
                }
                self.result=Some(a);
            },
            Err(e)=>self.error=Some(format!("{e:#}"))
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
    pub fn show(&mut self,ui:&mut egui::Ui,bytes:&[u8]){
        self.poll();
        if let Some(p)=&self.playback{
            self.position=p.position();
            if p.sink.empty(){
                self.position=self.result.as_ref().map(|a|a.wave.frames as f64/a.rate as f64).unwrap_or(0.);
                self.playback=None;
            }else if !p.sink.is_paused(){ui.ctx().request_repaint_after(Duration::from_millis(50));}
        }
        ui.strong("OGG 사운드 미리보기");
        ui.weak(format!("원본 데이터 · {} bytes · 읽기 전용 분석",bytes.len()));
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none()&&self.playback.is_none()&&bytes.len()<=MAX_INPUT,egui::Button::new("파형 분석")).clicked(){self.start(bytes,ui.ctx(),false);}
            if let Some(p)=&self.pending{
                ui.spinner();
                if ui.button(if p.playback{"재생 준비 취소"}else{"분석 취소"}).clicked(){p.cancel.store(true,Ordering::Relaxed);}
            }
        });
        ui.horizontal_wrapped(|ui|{
            if let Some(p)=&self.playback{
                if ui.button(if p.sink.is_paused(){"재개"}else{"일시정지"}).clicked(){
                    if p.sink.is_paused(){p.sink.play();}else{p.sink.pause();}
                    ui.ctx().request_repaint();
                }
            }else if ui.add_enabled(self.pending.is_none()&&bytes.len()<=MAX_INPUT,egui::Button::new("재생")).clicked(){self.start(bytes,ui.ctx(),true);}
            if ui.add_enabled(self.playback.is_some()||self.pending.as_ref().is_some_and(|p|p.playback),egui::Button::new("정지")).clicked(){self.stop_playback();}
            if ui.add(egui::Slider::new(&mut self.volume,0..=100).text("볼륨 %")).changed(){
                if let Some(p)=&self.playback{p.sink.set_volume(volume_gain(self.volume));}
            }
        });
        if self.pending.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if bytes.len()>MAX_INPUT{ui.weak("32 MiB 초과 파일은 분석하지 않습니다. 파일 교체/내보내기는 유지됩니다.");}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        let mut seek_request=None;
        let mut loop_changed=false;
        let mut apply_selection=false;
        if let Some(a)=&self.result{
            let duration=a.wave.frames as f64/a.rate as f64;
            ui.label(format!("Vorbis · {} Hz · {} 채널 · {:.3}초 · {} PCM 프레임",a.rate,a.wave.channels,duration,a.wave.frames));
            ui.label(format!("재생 위치 {:.2} / {:.2}초",self.position.clamp(0.,duration),duration));
            ui.weak(format!("피크 {:.1}% · 파형 버킷 {}개",a.wave.peak as f64/32768.*100.,a.wave.bins.len()));
            let mut mode=self.loop_mode;
            let mut region=self.region.unwrap_or(Range{start:0,end:a.wave.frames});
            let old=region;
            ui.add_enabled_ui(self.pending.is_none(),|ui|{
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
                if ui.add_enabled(self.selected.is_some()&&self.pending.is_none(),egui::Button::new("선택 구간 반복")).clicked(){apply_selection=true;}
                if ui.add_enabled(self.selected.is_some(),egui::Button::new("선택 해제")).clicked(){self.selected=None;self.drag_anchor=None;}
                if ui.button("전체 선택").clicked(){self.selected=Range::new(0,total,total);}
            });
            for ch in 0..a.wave.channels{
                ui.label(format!("채널 {}",ch+1));
                let (rect,response)=ui.allocate_exact_size(Vec2::new(ui.available_width().max(1.),60.),egui::Sense::click_and_drag());
                let to_frame=|pos:Pos2|fraction_frame(view,((pos.x-rect.left())/rect.width())as f64);
                if self.pending.is_none(){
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
        ui.weak("클릭: 탐색 · 드래그: 구간 선택 · 파형 확대는 저장된 피크 해상도까지 · 원본 파일 변경 없음");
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
        p.pending=Some(Pending{rx,cancel:flag.clone(),playback:true});p.position=1.;
        p.stop_playback();assert!(flag.load(Ordering::Relaxed));assert_eq!(p.position,0.);
        let (_tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));
        p.pending=Some(Pending{rx,cancel:flag.clone(),playback:false});p.stop_playback();assert!(!flag.load(Ordering::Relaxed));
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
    #[test]fn sample_budget_checks_before_mutation(){
        let mut w=Wave::new(2).unwrap();w.frames=MAX_SAMPLES/2;
        assert!(w.push(&[1,2],&AtomicBool::new(false)).is_err());assert_eq!(w.frames,MAX_SAMPLES/2);
    }
}
