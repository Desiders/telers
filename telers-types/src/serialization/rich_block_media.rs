use super::Serialize;

#[cfg(feature = "deser")]
use deser::{
    ser::{Emit, SerializeHandle},
    Error, State,
};

pub(crate) trait RichBlockMedia: Serialize {
    const TYPE: &'static str;
}

#[derive(Serialize)]
struct TaggedMedia<M> {
    #[cfg_attr(not(feature = "deser"), serde(rename = "type"))]
    #[cfg_attr(feature = "deser", deser(rename = "type"))]
    media_type: &'static str,
    #[cfg_attr(not(feature = "deser"), serde(flatten))]
    #[cfg_attr(feature = "deser", deser(flatten))]
    media: M,
}

/// Adds the `type` discriminator to the media object inside a rich block.
pub(crate) struct WithMediaType;

#[cfg(not(feature = "deser"))]
impl WithMediaType {
    pub(crate) fn serialize<M: RichBlockMedia, S: serde::Serializer>(
        media: &M,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        TaggedMedia {
            media_type: M::TYPE,
            media,
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "deser")]
impl<M: RichBlockMedia> Serialize<M> for WithMediaType {
    fn serialize<'a>(media: &'a M, state: &mut State) -> Result<Emit<'a>, Error> {
        let tagged = TaggedMedia {
            media_type: M::TYPE,
            media,
        };
        Ok(Emit::Forward(SerializeHandle::arena(tagged, state)))
    }
}
