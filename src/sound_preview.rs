//! Read-only bounded Ogg Vorbis inspection. No audio device is opened here.
use anyhow::{bail,Context,Result};
use eframe::egui::{self,Color32,Pos2,Rect,Stroke,Vec2};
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
fn analyze(bytes:Vec<u8>,cancel:&AtomicBool)->Result<Analysis>{
    if bytes.len()>MAX_INPUT{bail!("OGG exceeds 32 MiB analysis limit");}
    if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
    let mut reader=OggStreamReader::new(Cursor::new(bytes)).context("Invalid or unsupported Ogg Vorbis header")?;
    let rate=reader.ident_hdr.audio_sample_rate;
    let channels=reader.ident_hdr.audio_channels as usize;
    if !(1..=192_000).contains(&rate){bail!("Unsupported sample rate");}
    let serial=reader.stream_serial();
    let mut wave=Wave::new(channels)?;
    for _ in 0..MAX_PACKETS{
        if cancel.load(Ordering::Relaxed){bail!("Cancelled");}
        let packet=reader.read_dec_packet_itl().context("Vorbis packet decode failed")?;
        if reader.stream_serial()!=serial{bail!("Chained Vorbis streams are not supported");}
        let Some(packet)=packet else{
            if wave.frames==0{bail!("No audio samples");}
            return Ok(Analysis{rate,wave:wave.finish()});
        };
        wave.push(&packet,cancel)?;
    }
    bail!("OGG packet limit exceeded")
}
#[derive(Default)]
pub struct Preview{
    result:Option<Analysis>,error:Option<String>,
    pending:Option<(mpsc::Receiver<Result<Analysis>>,Arc<AtomicBool>)>,
}
impl Drop for Preview{fn drop(&mut self){if let Some((_,flag))=&self.pending{flag.store(true,Ordering::Relaxed);}}}
impl Preview{
    fn start(&mut self,bytes:&[u8],ctx:&egui::Context){
        if self.pending.is_some(){return;}
        if bytes.len()>MAX_INPUT{self.error=Some("OGG 분석 한도: 32 MiB".into());return;}
        let Some(lease)=Lease::acquire()else{self.error=Some("다른 사운드 분석이 진행 중입니다. 완료 후 다시 시도하세요.".into());return;};
        let bytes=bytes.to_vec();let (tx,rx)=mpsc::channel();let flag=Arc::new(AtomicBool::new(false));let cancel=flag.clone();let ctx=ctx.clone();
        let result=std::thread::Builder::new().name("vorbis-analysis".into()).spawn(move||{
            let result=analyze(bytes,&cancel);drop(lease);let _=tx.send(result);ctx.request_repaint();
        });
        match result{Ok(_)=>{self.pending=Some((rx,flag));self.error=None;self.result=None;},Err(e)=>self.error=Some(e.to_string())}
    }
    fn poll(&mut self){
        let result=match self.pending.as_ref().map(|(rx,_)|rx.try_recv()){
            Some(Ok(r))=>r,Some(Err(mpsc::TryRecvError::Disconnected))=>Err(anyhow::anyhow!("Audio analysis worker stopped")),_=>return,
        };
        self.pending=None;
        match result{Ok(a)=>{self.result=Some(a);self.error=None;},Err(e)=>self.error=Some(format!("{e:#}"))}
    }
    pub fn show(&mut self,ui:&mut egui::Ui,bytes:&[u8]){
        self.poll();
        ui.strong("OGG 사운드 분석");
        ui.weak(format!("원본 데이터 · {} bytes · 읽기 전용 분석",bytes.len()));
        ui.horizontal_wrapped(|ui|{
            if ui.add_enabled(self.pending.is_none()&&bytes.len()<=MAX_INPUT,egui::Button::new("파형 분석")).clicked(){self.start(bytes,ui.ctx());}
            if let Some((_,flag))=&self.pending{
                ui.spinner();
                if ui.button("분석 취소").clicked(){flag.store(true,Ordering::Relaxed);}
            }
        });
        if self.pending.is_some(){ui.ctx().request_repaint_after(Duration::from_millis(100));}
        if bytes.len()>MAX_INPUT{ui.weak("32 MiB 초과 파일은 분석하지 않습니다. 파일 교체/내보내기는 유지됩니다.");}
        if let Some(e)=&self.error{ui.colored_label(Color32::YELLOW,e);}
        if let Some(a)=&self.result{
            let duration=a.wave.frames as f64/a.rate as f64;
            ui.label(format!("Vorbis · {} Hz · {} 채널 · {:.3}초 · {} PCM 프레임",a.rate,a.wave.channels,duration,a.wave.frames));
            ui.weak(format!("피크 {:.1}% · 파형 버킷 {}개",a.wave.peak as f64/32768.*100.,a.wave.bins.len()));
            for ch in 0..a.wave.channels{
                ui.label(format!("채널 {}",ch+1));
                let (rect,_)=ui.allocate_exact_size(Vec2::new(ui.available_width().max(1.),60.),egui::Sense::hover());
                let painter=ui.painter_at(rect);
                painter.rect_filled(rect,3.,ui.visuals().extreme_bg_color);
                let mid=rect.center().y;let half=rect.height()*0.46;
                painter.line_segment([Pos2::new(rect.left(),mid),Pos2::new(rect.right(),mid)],Stroke::new(1.,ui.visuals().weak_text_color()));
                // Aggregate bins by display column instead of drawing thousands of overlapping lines.
                let cols=(rect.width().ceil()as usize).clamp(1,MAX_BINS).min(a.wave.bins.len().max(1));
                for x in 0..cols{
                    let start=x*a.wave.bins.len()/cols;let end=(x+1)*a.wave.bins.len()/cols;
                    let peak=a.wave.bins[start..end].iter().fold(Peak::default(),|acc,p|acc.merge(p[ch]));
                    let px=rect.left()+(x as f32+0.5)*rect.width()/cols as f32;
                    let y1=mid-peak.high as f32/32768.*half;let y2=mid-peak.low as f32/32768.*half;
                    painter.line_segment([Pos2::new(px,y1),Pos2::new(px,y2)],Stroke::new(1.,Color32::from_rgb(85,170,220)));
                }
                if let Some(pos)=ui.ctx().pointer_hover_pos().filter(|p|rect.contains(*p)){
                    let t=((pos.x-rect.left())/rect.width()).clamp(0.,1.);
                    let x=rect.left()+rect.width()*t;
                    painter.line_segment([Pos2::new(x,rect.top()),Pos2::new(x,rect.bottom())],Stroke::new(1.,Color32::WHITE));
                    painter.text(Pos2::new(x.min(rect.right()-45.).max(rect.left()),rect.top()+2.),egui::Align2::LEFT_TOP,format!("{:.2}s",duration*t as f64),egui::FontId::monospace(10.),ui.visuals().text_color());
                }
            }
            ui.horizontal(|ui|{ui.weak("0초");ui.allocate_space(Vec2::new((ui.available_width()-70.).max(0.),0.));ui.weak(format!("{duration:.2}초"));});
        }
        ui.weak("재생 장치 연결 및 재생/편집 기능은 다음 단계입니다.");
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
    #[test]fn sample_budget_checks_before_mutation(){
        let mut w=Wave::new(2).unwrap();w.frames=MAX_SAMPLES/2;
        assert!(w.push(&[1,2],&AtomicBool::new(false)).is_err());assert_eq!(w.frames,MAX_SAMPLES/2);
    }
}
