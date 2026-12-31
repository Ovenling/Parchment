use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    Auto,
    L,
    M,
    Q,
    H,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Square,
    Rounded,
    Circle,
    Diamond,
    Triangle,
    Hexagon,
    Star,
    Image,
    Path,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rounding {
    Auto,
    Cell,
    Continuous,
}

pub type Color = [u8; 4];
pub const BLACK: Color = [0, 0, 0, 255];
pub const WHITE: Color = [255; 4];
pub const MAX_WIDTH: f64 = 4096.;
pub const MAX_PAYLOAD_BYTES: usize = 256;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub value: String,
    pub width: f64,
    pub quiet_zone: f64,
    pub level: Level,
    pub foreground: Color,
    pub background: Color,
    pub border_color: Color,
    pub border_width: f64,
    pub border_radius: f64,
    pub shape: Shape,
    pub gap: f64,
    pub radius: Option<f64>,
    pub rounding: Rounding,
    pub cell_border_width: f64,
    pub cell_border_color: Color,
    pub path: String,
    pub viewbox: [f64; 4],
    pub center_size: Option<f64>,
    pub center_padding: f64,
    pub center_radius: f64,
    pub center_background: Option<Color>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            value: String::new(),
            width: 220.,
            quiet_zone: 4.,
            level: Level::Auto,
            foreground: BLACK,
            background: WHITE,
            border_color: BLACK,
            border_width: 0.,
            border_radius: 0.,
            shape: Shape::Square,
            gap: 0.,
            radius: None,
            rounding: Rounding::Auto,
            cell_border_width: 0.,
            cell_border_color: BLACK,
            path: "M0 0H1V1H0Z".into(),
            viewbox: [0., 0., 1., 1.],
            center_size: None,
            center_padding: 1.,
            center_radius: 0.,
            center_background: None,
        }
    }
}

impl State {
    pub(super) fn search_text(&self) -> String {
        self.value.clone()
    }

    pub(super) fn use_image(&mut self) {
        self.shape = Shape::Image;
    }

    pub fn logo_size(&self) -> f64 {
        self.center_size.unwrap_or(self.width * 0.10)
    }

    pub fn cell_radius(&self, pixel: f64) -> f64 {
        self.radius.unwrap_or(if self.shape == Shape::Rounded {
            pixel * 0.18
        } else {
            0.
        })
    }

    pub fn connected(&self) -> bool {
        self.gap == 0.
            && matches!(self.shape, Shape::Square | Shape::Rounded)
            && match self.rounding {
                Rounding::Auto => {
                    self.shape == Shape::Rounded || self.radius.is_some_and(|r| r > 0.)
                }
                Rounding::Cell => false,
                Rounding::Continuous => true,
            }
    }
}
