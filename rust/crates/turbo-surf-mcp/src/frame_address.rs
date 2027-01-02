//! Resolve only actual documents owned by this actor and Page.
use super::*;
#[derive(Clone, Debug)]
pub(crate) enum Query {
    Main,
    Id(String),
    Lookup(turbo_surf_render::FrameLookup),
}
impl Owner {
    pub(super) fn resolve_frame(
        &mut self,
        mut address: Address,
        query: Query,
        deadline: Instant,
    ) -> Result<Value, String> {
        if Instant::now() >= deadline {
            return Err("Frame selection timed out".into());
        }
        self.page.check_frame_resolution_capacity()?;
        let document = match query {
            Query::Main => {
                address.frame = None;
                address.document_generation = None;
                self.document(&address)?
            }
            Query::Id(frame) => {
                address.frame = Some(frame);
                self.document(&address)?
            }
            Query::Lookup(lookup) => {
                let parent = self.document(&address)?;
                self.page
                    .resolve_frame_document(&parent, &lookup, deadline)?
            }
        };
        if Instant::now() >= deadline {
            return Err("Frame selection timed out".into());
        }
        Ok(
            json!({"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation(),"main":document.is_main_frame(),"url":document.url()}),
        )
    }
}
