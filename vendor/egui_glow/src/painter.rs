//! One painter for every computer: the graphics card draws where OpenGL 2 or newer is there, the
//! processor elsewhere.

use std::sync::Arc;

pub use crate::card::{CallbackFn, Context, PainterError};
use crate::shader_version::ShaderVersion;
use crate::{card, soft};

/// Paints egui and manages its textures. It must be destroyed with [`Painter::destroy`] before it is
/// dropped. All egui viewports share the same painter.
#[allow(clippy::large_enum_variant)]
pub enum Painter {
    Card(card::Painter),
    Soft(soft::Painter),
}

impl Painter {
    /// # Errors
    /// When the shaders do not compile, or an old OpenGL cannot even show a picture.
    pub fn new(gl: Arc<glow::Context>, shader_prefix: &str, shader_version: Option<ShaderVersion>, dithering: bool) -> Result<Self, PainterError> {
        use glow::HasContext as _;
        if gl.version().major < 2 {
            return soft::Painter::new(gl).map(Self::Soft);
        }
        card::Painter::new(gl, shader_prefix, shader_version, dithering).map(Self::Card)
    }

    pub fn gl(&self) -> &Arc<glow::Context> {
        match self {
            Self::Card(painter) => painter.gl(),
            Self::Soft(painter) => painter.gl(),
        }
    }

    pub fn max_texture_side(&self) -> usize {
        match self {
            Self::Card(painter) => painter.max_texture_side(),
            Self::Soft(_) => soft::Painter::MAX_TEXTURE_SIDE,
        }
    }

    pub fn intermediate_fbo(&self) -> Option<glow::Framebuffer> {
        match self {
            Self::Card(painter) => painter.intermediate_fbo(),
            Self::Soft(_) => None,
        }
    }

    pub fn clear(&self, screen_size_in_pixels: [u32; 2], clear_color: [f32; 4]) {
        clear(self.gl(), screen_size_in_pixels, clear_color);
    }

    pub fn paint_and_update_textures(
        &mut self,
        screen_size_px: [u32; 2],
        pixels_per_point: f32,
        clipped_primitives: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
    ) {
        for (id, image_delta) in &textures_delta.set {
            self.set_texture(*id, image_delta);
        }
        self.paint_primitives(screen_size_px, pixels_per_point, clipped_primitives);
        for &id in &textures_delta.free {
            self.free_texture(id);
        }
    }

    pub fn paint_primitives(&mut self, screen_size_px: [u32; 2], pixels_per_point: f32, clipped_primitives: &[egui::ClippedPrimitive]) {
        match self {
            Self::Card(painter) => painter.paint_primitives(screen_size_px, pixels_per_point, clipped_primitives),
            Self::Soft(painter) => painter.paint(screen_size_px, pixels_per_point, clipped_primitives),
        }
    }

    pub fn set_texture(&mut self, tex_id: egui::TextureId, delta: &egui::epaint::ImageDelta) {
        match self {
            Self::Card(painter) => painter.set_texture(tex_id, delta),
            Self::Soft(painter) => painter.canvas.set_texture(tex_id, delta),
        }
    }

    pub fn free_texture(&mut self, tex_id: egui::TextureId) {
        match self {
            Self::Card(painter) => painter.free_texture(tex_id),
            Self::Soft(painter) => painter.canvas.free_texture(tex_id),
        }
    }

    pub fn texture(&self, texture_id: egui::TextureId) -> Option<glow::Texture> {
        match self {
            Self::Card(painter) => painter.texture(texture_id),
            Self::Soft(_) => None,
        }
    }

    /// On the processor there are no textures of OpenGL: nothing is drawn for such an id.
    pub fn register_native_texture(&mut self, native: glow::Texture) -> egui::TextureId {
        match self {
            Self::Card(painter) => painter.register_native_texture(native),
            Self::Soft(_) => egui::TextureId::User(1 << 32),
        }
    }

    pub fn replace_native_texture(&mut self, id: egui::TextureId, replacing: glow::Texture) {
        if let Self::Card(painter) = self {
            painter.replace_native_texture(id, replacing);
        }
    }

    pub fn read_screen_rgba(&self, size: [u32; 2]) -> egui::ColorImage {
        match self {
            Self::Card(painter) => painter.read_screen_rgba(size),
            Self::Soft(painter) => painter.canvas.picture().clone(),
        }
    }

    pub fn destroy(&mut self) {
        if let Self::Card(painter) = self {
            painter.destroy();
        }
    }
}

pub fn clear(gl: &glow::Context, screen_size_in_pixels: [u32; 2], clear_color: [f32; 4]) {
    use glow::HasContext as _;
    if gl.version().major < 2 {
        // the window keeps its picture, of which only the parts that change are sent
        soft::remember_back(clear_color);
    } else {
        card::clear(gl, screen_size_in_pixels, clear_color);
    }
}
