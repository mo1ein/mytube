use eframe::egui;

/// The player outline in page coordinates, including any letterbox bars.
#[derive(Clone, Copy)]
pub struct VideoMask {
    pub frame: egui::Rect,
    pub radius: u8,
}

impl VideoMask {
    /// A docked control shares only the outer corners it reaches.
    pub fn corners(self, rect: egui::Rect) -> egui::CornerRadius {
        let rect = rect.expand(0.01);
        let corner = |pos| if rect.contains(pos) { self.radius } else { 0 };
        egui::CornerRadius {
            nw: corner(self.frame.left_top()),
            ne: corner(self.frame.right_top()),
            sw: corner(self.frame.left_bottom()),
            se: corner(self.frame.right_bottom()),
        }
    }
}
