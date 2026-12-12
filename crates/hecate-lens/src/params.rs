//! The SPA pods a cast offers PipeWire (formats, buffers, metas) and the parsing of the format
//! a consumer picks.
//!
//! DMA-BUF negotiation follows PipeWire's documented dance (doc/dma-buf.dox): the producer offers
//! each format with every modifier it can render, the modifier property marked MANDATORY and
//! DONT_FIXATE; when the negotiated format still carries a modifier *list*, the producer picks one
//! by allocating a buffer with that list, then offers the format again with only that modifier,
//! and allocates its buffers once the format comes back fixed. Every format is also offered
//! without a modifier, which is the shm path.

use pipewire::spa;
use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use spa::param::video::VideoFormat;
use spa::pod::deserialize::PodDeserializer;
use spa::pod::{ChoiceValue, Object, Property, PropertyFlags, Value};
use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id, Rectangle, SpaTypes};

use crate::format::Pixel;

pub fn to_bytes(obj: Object) -> Vec<u8> {
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .expect("serialising a pod into memory cannot fail")
        .0
        .into_inner()
}

fn prop(key: u32, value: Value) -> Property {
    Property {
        key,
        flags: PropertyFlags::empty(),
        value,
    }
}

/// What a format offer carries about modifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Modifiers {
    /// No modifier property: shm (memfd) buffers.
    None,
    /// Any of these (DONT_FIXATE: the producer picks after negotiation).
    Choose(Vec<u64>),
    /// Exactly this one.
    Fixed(u64),
}

/// One `EnumFormat` param: raw video in `pixel`, `width`×`height`, variable frame rate up to
/// `max_fps`.
pub fn enum_format(pixel: Pixel, width: u32, height: u32, max_fps: u32, modifiers: &Modifiers) -> Vec<u8> {
    let max_fps = max_fps.max(1);
    let mut properties = vec![
        prop(
            FormatProperties::MediaType.as_raw(),
            Value::Id(Id(MediaType::Video.as_raw())),
        ),
        prop(
            FormatProperties::MediaSubtype.as_raw(),
            Value::Id(Id(MediaSubtype::Raw.as_raw())),
        ),
        prop(
            FormatProperties::VideoFormat.as_raw(),
            Value::Id(Id(pixel.spa().as_raw())),
        ),
    ];
    match modifiers {
        Modifiers::None => (),
        Modifiers::Choose(mods) => properties.push(Property {
            key: FormatProperties::VideoModifier.as_raw(),
            flags: PropertyFlags::MANDATORY | PropertyFlags::DONT_FIXATE,
            value: Value::Choice(ChoiceValue::Long(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Enum {
                    default: mods[0] as i64,
                    alternatives: mods.iter().map(|m| *m as i64).collect(),
                },
            ))),
        }),
        Modifiers::Fixed(m) => properties.push(Property {
            key: FormatProperties::VideoModifier.as_raw(),
            flags: PropertyFlags::MANDATORY,
            value: Value::Long(*m as i64),
        }),
    }
    properties.extend([
        prop(
            FormatProperties::VideoSize.as_raw(),
            Value::Rectangle(Rectangle { width, height }),
        ),
        // Damage driven: no fixed rate, at most `max_fps`.
        prop(
            FormatProperties::VideoFramerate.as_raw(),
            Value::Fraction(Fraction { num: 0, denom: 1 }),
        ),
        prop(
            FormatProperties::VideoMaxFramerate.as_raw(),
            Value::Choice(ChoiceValue::Fraction(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: Fraction {
                        num: max_fps,
                        denom: 1,
                    },
                    min: Fraction { num: 1, denom: 1 },
                    max: Fraction {
                        num: max_fps,
                        denom: 1,
                    },
                },
            ))),
        ),
    ]);
    to_bytes(Object {
        type_: SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties,
    })
}

/// The `Buffers` param: `blocks` planes, each `size` bytes with `stride`, of `data_type`
/// (`SPA_DATA_MemFd` or `SPA_DATA_DmaBuf`).
pub fn buffers(blocks: u32, size: u32, stride: u32, data_type: u32) -> Vec<u8> {
    use spa::sys::*;
    to_bytes(Object {
        type_: SPA_TYPE_OBJECT_ParamBuffers,
        id: SPA_PARAM_Buffers,
        properties: vec![
            prop(
                SPA_PARAM_BUFFERS_buffers,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: 4,
                        min: 2,
                        max: 8,
                    },
                ))),
            ),
            prop(SPA_PARAM_BUFFERS_blocks, Value::Int(blocks as i32)),
            prop(SPA_PARAM_BUFFERS_size, Value::Int(size as i32)),
            prop(SPA_PARAM_BUFFERS_stride, Value::Int(stride as i32)),
            // A flags choice, as xdg-desktop-portal-wlr sends it: OBS fails "alloc buffers:
            // Invalid argument" on a plain Int (P0).
            prop(
                SPA_PARAM_BUFFERS_dataType,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: 1 << data_type,
                        flags: vec![],
                    },
                ))),
            ),
        ],
    })
}

/// A `Meta` param asking for a metadata block of `kind` and `size` bytes on every buffer.
pub fn meta(kind: u32, size: usize) -> Vec<u8> {
    use spa::sys::*;
    to_bytes(Object {
        type_: SPA_TYPE_OBJECT_ParamMeta,
        id: SPA_PARAM_Meta,
        properties: vec![
            prop(SPA_PARAM_META_type, Value::Id(Id(kind))),
            prop(SPA_PARAM_META_size, Value::Int(size as i32)),
        ],
    })
}

/// Largest cursor bitmap carried in `SPA_META_Cursor` (a 48 px cursor at scale 2 is 96 px).
pub const CURSOR_MAX: u32 = 256;

/// Size of the cursor meta for a `CURSOR_MAX` square ARGB bitmap.
pub fn cursor_meta_size() -> usize {
    size_of::<spa::sys::spa_meta_cursor>()
        + size_of::<spa::sys::spa_meta_bitmap>()
        + (CURSOR_MAX * CURSOR_MAX * 4) as usize
}

/// The format a consumer settled on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Negotiated {
    pub pixel: Pixel,
    pub width: u32,
    pub height: u32,
    pub max_fps: Option<(u32, u32)>,
    pub modifiers: Modifiers,
}

/// A choice of one value (`SPA_CHOICE_None`) is that value: PipeWire hands negotiated formats
/// back with every property wrapped that way.
fn unwrap_none(v: Value) -> Value {
    match v {
        Value::Choice(c) => match c {
            ChoiceValue::Bool(Choice(_, ChoiceEnum::None(x))) => Value::Bool(x),
            ChoiceValue::Int(Choice(_, ChoiceEnum::None(x))) => Value::Int(x),
            ChoiceValue::Long(Choice(_, ChoiceEnum::None(x))) => Value::Long(x),
            ChoiceValue::Float(Choice(_, ChoiceEnum::None(x))) => Value::Float(x),
            ChoiceValue::Double(Choice(_, ChoiceEnum::None(x))) => Value::Double(x),
            ChoiceValue::Id(Choice(_, ChoiceEnum::None(x))) => Value::Id(x),
            ChoiceValue::Rectangle(Choice(_, ChoiceEnum::None(x))) => Value::Rectangle(x),
            ChoiceValue::Fraction(Choice(_, ChoiceEnum::None(x))) => Value::Fraction(x),
            other => Value::Choice(other),
        },
        other => other,
    }
}

/// Parse a `Format` (or `EnumFormat`) pod. `None` for anything that isn't raw video in one of
/// our formats.
pub fn parse_format(bytes: &[u8]) -> Option<Negotiated> {
    let (_, value) = PodDeserializer::deserialize_any_from(bytes).ok()?;
    let Value::Object(obj) = value else { return None };
    let mut pixel = None;
    let mut size = None;
    let mut max_fps = None;
    let mut modifiers = Modifiers::None;
    for p in obj.properties {
        let key = p.key;
        let dont_fixate = p.flags.contains(PropertyFlags::DONT_FIXATE);
        // A one-value choice is kept for the modifier only when it still asks us to pick.
        let value = if key == FormatProperties::VideoModifier.as_raw() && dont_fixate {
            p.value
        } else {
            unwrap_none(p.value)
        };
        let p = Property {
            key,
            flags: p.flags,
            value,
        };
        if key == FormatProperties::MediaType.as_raw() {
            if !matches!(p.value, Value::Id(Id(t)) if t == MediaType::Video.as_raw()) {
                return None;
            }
        } else if key == FormatProperties::MediaSubtype.as_raw() {
            if !matches!(p.value, Value::Id(Id(t)) if t == MediaSubtype::Raw.as_raw()) {
                return None;
            }
        } else if key == FormatProperties::VideoFormat.as_raw() {
            pixel = match p.value {
                Value::Id(Id(f)) => Pixel::from_spa(VideoFormat::from_raw(f)),
                _ => None,
            };
        } else if key == FormatProperties::VideoSize.as_raw() {
            size = match p.value {
                Value::Rectangle(r) => Some((r.width, r.height)),
                _ => None,
            };
        } else if key == FormatProperties::VideoMaxFramerate.as_raw() {
            max_fps = match p.value {
                Value::Fraction(f) => Some((f.num, f.denom)),
                Value::Choice(ChoiceValue::Fraction(Choice(
                    _,
                    ChoiceEnum::None(f) | ChoiceEnum::Range { default: f, .. },
                ))) => Some((f.num, f.denom)),
                _ => None,
            };
        } else if key == FormatProperties::VideoModifier.as_raw() {
            modifiers = match p.value {
                Value::Long(m) => Modifiers::Fixed(m as u64),
                Value::Choice(ChoiceValue::Long(Choice(_, c))) => {
                    let mods: Vec<u64> = match c {
                        ChoiceEnum::None(m) => vec![m as u64],
                        ChoiceEnum::Enum {
                            default,
                            alternatives,
                        } => {
                            let mut v = vec![default as u64];
                            for a in alternatives {
                                if !v.contains(&(a as u64)) {
                                    v.push(a as u64);
                                }
                            }
                            v
                        }
                        _ => return None,
                    };
                    if !dont_fixate && mods.len() == 1 {
                        Modifiers::Fixed(mods[0])
                    } else {
                        Modifiers::Choose(mods)
                    }
                }
                _ => return None,
            };
        }
    }
    let (width, height) = size?;
    Some(Negotiated {
        pixel: pixel?,
        width,
        height,
        max_fps,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shm_format_round_trips() {
        let b = enum_format(Pixel::Xrgb8888, 1920, 1080, 60, &Modifiers::None);
        let n = parse_format(&b).unwrap();
        assert_eq!(n.pixel, Pixel::Xrgb8888);
        assert_eq!((n.width, n.height), (1920, 1080));
        assert_eq!(n.max_fps, Some((60, 1)));
        assert_eq!(n.modifiers, Modifiers::None);
    }

    #[test]
    fn modifier_lists_keep_dont_fixate() {
        let mods = vec![0x0200_0000_0000_0001, 0, 0x00ff_ffff_ffff_ffff];
        let b = enum_format(Pixel::Argb8888, 2560, 1440, 144, &Modifiers::Choose(mods.clone()));
        let n = parse_format(&b).unwrap();
        assert_eq!(n.pixel, Pixel::Argb8888);
        assert_eq!(n.modifiers, Modifiers::Choose(mods));

        // A one-entry list without DONT_FIXATE would be fixed; with it, it still asks us to pick.
        let b = enum_format(Pixel::Argb8888, 10, 10, 60, &Modifiers::Choose(vec![0]));
        assert_eq!(parse_format(&b).unwrap().modifiers, Modifiers::Choose(vec![0]));

        let b = enum_format(
            Pixel::Xbgr8888,
            10,
            10,
            60,
            &Modifiers::Fixed(0x0100_0000_0000_0002),
        );
        assert_eq!(
            parse_format(&b).unwrap().modifiers,
            Modifiers::Fixed(0x0100_0000_0000_0002)
        );
    }

    #[test]
    fn buffers_and_meta_pods_are_valid() {
        let b = buffers(1, 1920 * 4 * 1080, 1920 * 4, spa::sys::SPA_DATA_MemFd);
        assert!(spa::pod::Pod::from_bytes(&b).is_some());
        let (_, v) = PodDeserializer::deserialize_any_from(&b).unwrap();
        let Value::Object(o) = v else { panic!() };
        let dt = o
            .properties
            .iter()
            .find(|p| p.key == spa::sys::SPA_PARAM_BUFFERS_dataType)
            .unwrap();
        // The flags choice OBS needs.
        assert!(matches!(
            &dt.value,
            Value::Choice(ChoiceValue::Int(Choice(_, ChoiceEnum::Flags { default, .. })))
                if *default == 1 << spa::sys::SPA_DATA_MemFd
        ));
        let m = meta(spa::sys::SPA_META_Cursor, cursor_meta_size());
        assert!(spa::pod::Pod::from_bytes(&m).is_some());
    }

    #[test]
    fn negotiated_formats_wrap_values_in_choices() {
        // What PipeWire hands back: every value a one-entry choice.
        let wrap = |v: Value| -> Value {
            match v {
                Value::Id(x) => {
                    Value::Choice(ChoiceValue::Id(Choice(ChoiceFlags::empty(), ChoiceEnum::None(x))))
                }
                Value::Rectangle(x) => Value::Choice(ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::None(x),
                ))),
                Value::Fraction(x) => Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::None(x),
                ))),
                Value::Long(x) => Value::Choice(ChoiceValue::Long(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::None(x),
                ))),
                other => other,
            }
        };
        let b = enum_format(Pixel::Xrgb8888, 1920, 1080, 60, &Modifiers::Fixed(7));
        let (_, Value::Object(mut o)) = PodDeserializer::deserialize_any_from(&b).unwrap() else {
            panic!()
        };
        for p in &mut o.properties {
            p.value = wrap(std::mem::replace(&mut p.value, Value::None));
        }
        let n = parse_format(&to_bytes(o)).unwrap();
        assert_eq!(n.pixel, Pixel::Xrgb8888);
        assert_eq!((n.width, n.height), (1920, 1080));
        assert_eq!(n.modifiers, Modifiers::Fixed(7));
    }

    #[test]
    fn foreign_formats_are_refused() {
        let mut b = enum_format(Pixel::Xrgb8888, 8, 8, 30, &Modifiers::None);
        // Same pod with an NV12 format id put in by hand.
        let n = parse_format(&b).unwrap();
        assert_eq!(n.pixel, Pixel::Xrgb8888);
        let bgrx = VideoFormat::BGRx.as_raw().to_ne_bytes();
        let nv12 = VideoFormat::NV12.as_raw().to_ne_bytes();
        let at = b.windows(4).position(|w| w == bgrx).unwrap();
        b[at..at + 4].copy_from_slice(&nv12);
        assert_eq!(parse_format(&b), None);
    }
}
