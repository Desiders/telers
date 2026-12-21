//! Each rich block's media field has a single valid `type` discriminator.

macro_rules! tagged_media {
    // Deser's rename parser needs the tag as a bare literal token.
    ($module:ident, $media:ident, $tag:tt) => {
        mod $module {
            use $crate::{
                serialization::{Deserialize, Serialize},
                types::$media,
            };

            #[derive(Serialize, Deserialize)]
            #[cfg_attr(not(feature = "deser"), serde(tag = "type"))]
            #[cfg_attr(feature = "deser", deser(tag = "type"))]
            pub(super) enum Tagged<T> {
                #[cfg_attr(not(feature = "deser"), serde(rename = $tag))]
                #[cfg_attr(feature = "deser", deser(rename = $tag))]
                Media(T),
            }

            impl From<Tagged<$media>> for $media {
                fn from(Tagged::Media(media): Tagged<Self>) -> Self {
                    media
                }
            }

            #[cfg(not(feature = "deser"))]
            pub(super) fn serialize<S: serde::Serializer>(
                media: &$media,
                serializer: S,
            ) -> Result<S::Ok, S::Error> {
                Tagged::Media(media).serialize(serializer)
            }

            #[cfg(not(feature = "deser"))]
            pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<$media, D::Error> {
                Tagged::<$media>::deserialize(deserializer).map(Into::into)
            }

            #[cfg(feature = "deser")]
            pub(super) type DeserializeMedia = deser::adapters::FromInto<Tagged<$media>>;

            #[cfg(feature = "deser")]
            pub(super) struct SerializeMedia;

            #[cfg(feature = "deser")]
            impl Serialize<$media> for SerializeMedia {
                fn serialize<'a>(
                    media: &'a $media,
                    state: &mut deser::State,
                ) -> Result<deser::ser::Emit<'a>, deser::Error> {
                    Ok(deser::ser::Emit::Forward(
                        deser::ser::SerializeHandle::arena(Tagged::Media(media), state),
                    ))
                }
            }
        }
    };
}

pub(crate) use tagged_media;

#[cfg(test)]
mod tests {
    use crate::{
        serialization::from_str,
        types::{InputMediaPhoto, InputRichBlockPhoto},
    };

    #[test]
    fn photo_block_requires_photo_media() {
        let block =
            from_str::<InputRichBlockPhoto>(r#"{"photo":{"type":"photo","media":"chart-id"}}"#)
                .unwrap();
        let photo: InputMediaPhoto = block.photo;
        assert_eq!(photo.media.str_to_file(), "chart-id");

        for invalid in [
            r#"{"photo":{"type":"video","media":"chart-id"}}"#,
            r#"{"photo":{"media":"chart-id"}}"#,
        ] {
            assert!(
                from_str::<InputRichBlockPhoto>(invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
