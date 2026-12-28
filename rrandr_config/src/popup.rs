use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::data::auto::Auto;
use crate::data::color::Color;
use crate::data::enums::Weight;
use crate::de::{finite_non_neg_f32, finite_non_neg_f64};
use crate::MarkdownTable;

#[derive(Clone, Deserialize, Serialize, MarkdownTable)]
#[serde(default)]
/// Identify popup configuration
pub struct Popup {
    /// Resolution to popup size ratio
    #[serde(deserialize_with = "finite_non_neg_f64")]
    pub ratio: f64,
    /// Padding in mm
    #[serde(deserialize_with = "finite_non_neg_f64")]
    pub padding: f64,
    /// Margin from screen edge in mm
    #[serde(deserialize_with = "finite_non_neg_f64")]
    pub spacing: f64,
    /// Border width in mm
    #[serde(deserialize_with = "finite_non_neg_f64")]
    pub border_width: f64,
    /// Time in seconds the identify popup stays on screen
    #[serde(deserialize_with = "finite_non_neg_f32")]
    pub timeout: f32,
    #[table]
    pub font: Font,
    #[table]
    pub colors: Colors,
}

impl Default for Popup {
    fn default() -> Self {
        Self {
            ratio: 1. / 8.,
            padding: 5.,
            spacing: 10.,
            border_width: 1.,
            timeout: 2.5,
            font: Font::default(),
            colors: Colors::default(),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, MarkdownTable)]
#[serde(default)]
/// Identify popup font configuration
pub struct Font {
    /// Font family
    pub family: String,
    /// Font size in pt or `auto`
    pub size: Auto<u16>,
    /// Font weight
    pub weight: Weight,
}

impl Default for Font {
    fn default() -> Self {
        Self { family: "Sans".to_owned(), size: Auto::default(), weight: Weight::Bold }
    }
}

#[derive(Clone, Default, Deserialize, Serialize, MarkdownTable)]
#[serde(default)]
/// Identify popup colors
pub struct Colors {
    #[table]
    pub(crate) light: LightColors,
    #[table]
    pub(crate) dark: DarkColors,
}

#[derive(Clone, Deserialize, Serialize, MarkdownTable)]
#[serde(default)]
/// Identify popup light theme colors
pub struct LightColors {
    /// Text color
    pub text: Color,
    /// Background color
    pub background: Color,
    /// Border color
    pub border: Color,
}

impl Default for LightColors {
    fn default() -> Self {
        Self {
            text: Color::from_str("#000").unwrap_or_default(),
            background: Color::from_str("#f6f5f4").unwrap_or_default(),
            border: Color::from_str("#cdc7c2").unwrap_or_default(),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, MarkdownTable)]
#[serde(default)]
/// Identify popup dark theme colors
pub struct DarkColors {
    /// Text color
    pub text: Color,
    /// Background color
    pub background: Color,
    /// Border color
    pub border: Color,
}

impl Default for DarkColors {
    fn default() -> Self {
        Self {
            text: Color::from_str("#fff").unwrap_or_default(),
            background: Color::from_str("#353535").unwrap_or_default(),
            border: Color::from_str("#1b1b1b").unwrap_or_default(),
        }
    }
}
