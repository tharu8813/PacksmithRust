//! Keyboard commands are scoped to a focused pixel canvas.
use super::{Pixel,Tool,Clipboard,pixel_selection::Region};
use eframe::egui::{self,Event,Key,Modifiers,Response,Ui};
#[derive(Clone,Copy)]
enum Command{Tool(Tool),Undo,Redo,Copy,Cut,Paste,All,Deselect,Erase,Cancel}
fn key_command(key:Key,m:Modifiers)->Option<Command>{
    if m.alt{return None;}
    if m.command{
        return Some(match(key,m.shift){
            (Key::Z,false)=>Command::Undo,(Key::Z,true)|(Key::Y,false)=>Command::Redo,
            (Key::A,false)=>Command::All,(Key::C,false)=>Command::Copy,(Key::X,false)=>Command::Cut,(Key::V,false)=>Command::Paste,(Key::D,false)=>Command::Deselect,
            _=>return None
        });
    }
    if m.ctrl||m.mac_cmd||m.shift{return None;}
    Some(match key{
        Key::B=>Command::Tool(Tool::Pen),Key::E=>Command::Tool(Tool::Eraser),Key::G=>Command::Tool(Tool::Fill),Key::I=>Command::Tool(Tool::Pick),
        Key::M=>Command::Tool(Tool::Select),Key::V=>Command::Tool(Tool::Move),Key::L=>Command::Tool(Tool::Line),
        Key::R=>Command::Tool(Tool::Rectangle),Key::O=>Command::Tool(Tool::Ellipse),
        Key::Delete|Key::Backspace=>Command::Erase,Key::Escape=>Command::Cancel,_=>return None
    })
}
fn event_command(e:&Event)->Option<Command>{
    match e{
        Event::Copy=>Some(Command::Copy),Event::Cut=>Some(Command::Cut),Event::Paste(_)=>Some(Command::Paste),
        Event::Key{key,pressed:true,repeat:false,modifiers,..}=>key_command(*key,*modifiers),
        _=>None
    }
}
impl Pixel{
    fn apply_command(&mut self,cmd:Command,clipboard:&mut Clipboard)->bool{
        self.last=None;self.shape=None;self.selection.cancel_gesture();
        match cmd{
            Command::Tool(t)=>{self.tool=t;false},
            Command::Undo=>self.restore(false),Command::Redo=>self.restore(true),
            Command::Copy=>{self.selection_copy(clipboard);false},
            Command::Cut=>self.stack.editable()&&self.selection_copy(clipboard)&&self.selection_erase(),
            Command::Paste=>self.selection_paste(clipboard),
            Command::All=>{let(w,h)=self.stack.dims();self.selection.region=Some(Region{x:0,y:0,w,h});false},
            Command::Deselect=>{self.selection.clear();false},
            Command::Erase=>self.selection_erase(),
            Command::Cancel=>false
        }
    }
    pub(super) fn canvas_shortcuts(&mut self,ui:&Ui,r:&Response,clipboard:&mut Clipboard)->bool{
        if !ui.is_enabled()||!r.has_focus()||ui.input(|i|i.pointer.primary_down()){return false;}
        let command=ui.input_mut(|i|{
            // Some integrations emit Copy/Cut/Paste events as well as the
            // corresponding key. Handle only one action per frame.
            let command=i.events.iter().find_map(event_command);
            if command.is_some(){i.events.retain(|e|event_command(e).is_none());}
            command
        });
        command.is_some_and(|cmd|self.apply_command(cmd,clipboard))
    }
}
#[cfg(test)]
mod tests{
    use super::*;use image::{Rgba,RgbaImage};
    #[test]fn command_mapping_and_modifiers(){
        let ctrl=Modifiers{ctrl:true,command:true,..Default::default()};
        assert!(matches!(key_command(Key::Z,ctrl),Some(Command::Undo)));
        assert!(matches!(key_command(Key::Z,Modifiers{shift:true,..ctrl}),Some(Command::Redo)));
        assert!(matches!(key_command(Key::V,ctrl),Some(Command::Paste)));
        assert!(matches!(key_command(Key::V,Modifiers::default()),Some(Command::Tool(Tool::Move))));
        assert!(key_command(Key::S,ctrl).is_none());assert!(key_command(Key::B,Modifiers{alt:true,..Default::default()}).is_none());
        assert!(matches!(event_command(&Event::Copy),Some(Command::Copy)));
    }
    #[test]fn selection_shortcuts_share_history_and_clipboard(){
        let mut p=Pixel::new(RgbaImage::from_pixel(2,2,Rgba([1,2,3,255])));let mut clip=Clipboard::default();
        assert!(!p.apply_command(Command::All,&mut clip));
        assert!(p.apply_command(Command::Cut,&mut clip));p.changed();assert_eq!(p.image.get_pixel(0,0).0,[0;4]);
        assert!(p.apply_command(Command::Paste,&mut clip));p.changed();assert_eq!(p.image.get_pixel(0,0).0,[1,2,3,255]);
        assert!(p.apply_command(Command::Undo,&mut clip));assert_eq!(p.image.get_pixel(0,0).0,[0;4]);
        assert!(p.apply_command(Command::Redo,&mut clip));assert_eq!(p.image.get_pixel(0,0).0,[1,2,3,255]);
    }
    #[test]fn locked_cut_does_not_replace_clipboard(){
        let mut p=Pixel::new(RgbaImage::from_pixel(1,1,Rgba([1,2,3,255])));let mut clip=Clipboard::default();
        p.apply_command(Command::All,&mut clip);p.apply_command(Command::Copy,&mut clip);
        p.stack.layers[0].locked=true;assert!(!p.apply_command(Command::Cut,&mut clip));assert!(!p.apply_command(Command::Erase,&mut clip));
        let mut d=Pixel::new(RgbaImage::new(1,1));assert!(d.apply_command(Command::Paste,&mut clip));d.changed();assert_eq!(d.image.get_pixel(0,0).0,[1,2,3,255]);
    }
}
