//! Gallery IDs are local to a block. Reordering or editing a caption does
//! not change the database key of the underlying file.
use crate::model::{Attachment, Id, new_id};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Grid,
    Carousel,
    Masonry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: Id,
    pub image: Arc<Attachment>,
    pub caption: String,
}

impl Item {
    pub fn new(image: Arc<Attachment>) -> Self {
        Self {
            id: new_id(),
            image,
            caption: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub images: Vec<Item>,
    pub layout: Layout,
}

impl State {
    pub fn search_text(&self) -> String {
        self.images
            .iter()
            .flat_map(|item| [item.image.name.as_str(), item.caption.as_str()])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
