//! Update JPEG orientation while leaving the compressed scans and other metadata intact.

use std::ops::Range;

use anyhow::{bail, ensure, Context, Result};

const EXIF: &[u8] = b"Exif\0\0";
const EMPTY_TIFF: &[u8] = b"II\x2a\0\x08\0\0\0\0\0\0\0\0\0";
pub(super) const COLOR_CHANGE: &str = "Lark can't rotate this JPEG without changing its colors";

pub(super) enum Rotation {
    Lossless,
    Reencode { has_icc: bool },
}

pub(super) fn rotate(bytes: &mut Vec<u8>, right: bool) -> Result<Rotation> {
    let Segments {
        scan,
        exif,
        has_icc,
        components,
    } = segments(bytes)?.context(COLOR_CHANGE)?;
    let reencode = || {
        ensure!(matches!(components, Some(1 | 3)), COLOR_CHANGE);
        Ok(Rotation::Reencode { has_icc })
    };
    let tiff = exif.as_ref().map_or(EMPTY_TIFF, |range| {
        &bytes[range.start + 4 + EXIF.len()..range.end]
    });
    let Some(tiff) = rotate_tiff(tiff, right) else {
        return reencode();
    };
    let Ok(length) = u16::try_from(2 + EXIF.len() + tiff.len()) else {
        return reencode();
    };
    let range = match exif {
        Some(range) if range.start < scan => range,
        Some(range) => {
            bytes.drain(range);
            scan..scan
        }
        None => scan..scan,
    };
    bytes.splice(
        range,
        [b"\xff\xe1", &length.to_be_bytes()[..], EXIF, &tiff].concat(),
    );
    Ok(Rotation::Lossless)
}

struct Segments {
    scan: usize,
    exif: Option<Range<usize>>,
    has_icc: bool,
    components: Option<u8>,
}

fn segments(bytes: &[u8]) -> Result<Option<Segments>> {
    if !bytes.starts_with(b"\xff\xd8") {
        return Ok(None);
    }
    let mut at = 2;
    let mut entropy = false;
    let mut scan = None;
    let mut exif = None;
    let mut has_icc = false;
    let mut components = None;
    while at < bytes.len() {
        if entropy {
            let Some(next) = bytes[at..].iter().position(|&byte| byte == 0xff) else {
                break;
            };
            at += next;
        }
        if bytes[at] != 0xff {
            return Ok(None);
        }
        while bytes.get(at) == Some(&0xff) {
            at += 1;
        }
        let start = at - 1;
        let Some(&marker) = bytes.get(at) else { break };
        at += 1;
        match marker {
            0xd9 => break,
            0x00 | 0xd0..=0xd7 if entropy => continue,
            0x01 => continue,
            _ => {}
        }
        let Some(length) = bytes.get(at..at + 2) else {
            return Ok(None);
        };
        let end = at + usize::from(u16::from_be_bytes([length[0], length[1]]));
        let Some(data) = bytes.get(at + 2..end) else {
            return Ok(None);
        };
        match marker {
            0xe2 if data.starts_with(b"MPF\0") => {
                bail!("Cannot rotate a JPEG with multiple images (MPF)")
            }
            0xe2 if data.starts_with(b"ICC_PROFILE\0") => has_icc = true,
            0xe1 if exif.is_none() && data.starts_with(EXIF) => exif = Some(start..end),
            0xc0..=0xc2 if scan.is_none() => components = data.get(5).copied(),
            0xda => {
                scan.get_or_insert(start);
            }
            _ => {}
        }
        entropy = marker == 0xda || (entropy && marker == 0xdc);
        at = end;
    }
    Ok(scan.map(|scan| Segments {
        scan,
        exif,
        has_icc,
        components,
    }))
}

fn rotate_tiff(tiff: &[u8], right: bool) -> Option<Vec<u8>> {
    let little = match tiff.get(..4)? {
        b"II\x2a\0" => true,
        b"MM\0\x2a" => false,
        _ => return None,
    };
    let read_u16 = if little {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let read_u32 = if little {
        u32::from_le_bytes
    } else {
        u32::from_be_bytes
    };
    let write_u16 = if little {
        u16::to_le_bytes
    } else {
        u16::to_be_bytes
    };
    let write_u32 = if little {
        u32::to_le_bytes
    } else {
        u32::to_be_bytes
    };
    let offset = usize::try_from(read_u32(tiff.get(4..8)?.try_into().ok()?)).ok()?;
    if offset < 8 {
        return None;
    }
    let count = read_u16(tiff.get(offset..offset.checked_add(2)?)?.try_into().ok()?);
    let start = offset + 2;
    let end = start.checked_add(usize::from(count) * 12)?;
    let entries = tiff.get(start..end)?;
    let (records, _) = entries.as_chunks::<12>();
    let next = tiff.get(end..end.checked_add(4)?)?;
    let tag = |entry: &[u8; 12]| read_u16([entry[0], entry[1]]);
    let mut entry = [0; 12];
    entry[..2].copy_from_slice(&write_u16(0x0112));
    entry[2..4].copy_from_slice(&write_u16(3));
    entry[4..8].copy_from_slice(&write_u32(1));
    let mut updated = tiff.to_vec();
    if let Some(index) = records.iter().position(|entry| tag(entry) == 0x0112) {
        let at = start + index * 12;
        let value = if tiff[at + 2..at + 8] == entry[2..8] {
            read_u16([tiff[at + 8], tiff[at + 9]])
        } else {
            1
        };
        entry[8..10].copy_from_slice(&write_u16(turned(value, right)));
        updated[at..at + 12].copy_from_slice(&entry);
    } else {
        entry[8..10].copy_from_slice(&write_u16(turned(1, right)));
        // TIFF offsets are relative to the header. Leave their targets at the old offsets.
        if !updated.len().is_multiple_of(2) {
            updated.push(0);
        }
        let new_offset = u32::try_from(updated.len()).ok()?;
        updated[4..8].copy_from_slice(&write_u32(new_offset));
        updated.extend(write_u16(count.checked_add(1)?));
        let split = records
            .iter()
            .take_while(|entry| tag(entry) < 0x0112)
            .count()
            * 12;
        updated.extend_from_slice(&entries[..split]);
        updated.extend(entry);
        updated.extend_from_slice(&entries[split..]);
        updated.extend_from_slice(next);
    }
    Some(updated)
}

fn turned(exif: u16, right: bool) -> u16 {
    let turns = if right {
        [6, 7, 8, 5, 2, 3, 4, 1]
    } else {
        [8, 5, 6, 7, 4, 1, 2, 3]
    };
    let index = if (1..=8).contains(&exif) { exif - 1 } else { 0 };
    turns[usize::from(index)]
}

#[cfg(test)]
mod tests {
    use image::{metadata::Orientation, RgbImage};

    use super::*;

    fn with_full_exif(mut jpeg: Vec<u8>) -> Vec<u8> {
        let mut segment = [b"\xff\xe1\xff\xff", EXIF, EMPTY_TIFF].concat();
        segment.resize(2 + usize::from(u16::MAX), 0);
        jpeg.splice(2..2, segment);
        jpeg
    }

    fn rgb_jpeg() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[0; 36], 4, 3, image::ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn rotates_rgb_with_no_room_to_add_exif_orientation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, with_full_exif(rgb_jpeg())).unwrap();

        super::super::rotate_at(&path, true, &dir.path().join("undo")).unwrap();

        assert_eq!(image::image_dimensions(&path).unwrap(), (3, 4));
    }

    #[test]
    fn refuses_to_reencode_cmyk_or_jpegs_with_an_unreadable_icc_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let mut split_profile = rgb_jpeg();
        let segments = (1..=255)
            .flat_map(|seq| [b"\xff\xe2\0\x11ICC_PROFILE\0", &[seq, 255, b'p'][..]].concat());
        split_profile.splice(2..2, segments);

        for jpeg in [split_profile, include_bytes!("test-cmyk.jpg").to_vec()] {
            let original = with_full_exif(jpeg);
            std::fs::write(&path, &original).unwrap();
            let error = super::super::rotate_at(&path, true, &dir.path().join("undo")).unwrap_err();
            assert_eq!(
                error.to_string(),
                "Lark can't rotate this JPEG without changing its colors"
            );
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }

    #[test]
    fn moves_exif_between_progressive_scans_before_the_first_scan() {
        let header = b"\xff\xd8\xff\xc2\x00\x0b\x08\x00\x01\x00\x01\x01\x01\x11\x00";
        let first = b"\xff\xda\x00\x08\x01\x01\x00\x00\x00\x00\x7f";
        let second = b"\xff\xda\x00\x08\x01\x01\x00\x01\x3f\x00\x7f\xff\xd9";
        let exif = [b"\xff\xe1\x00\x16", EXIF, EMPTY_TIFF].concat();
        let mut bytes = [&header[..], first, &exif, second].concat();

        assert!(matches!(
            rotate(&mut bytes, true).unwrap(),
            Rotation::Lossless
        ));

        let Segments { scan, exif, .. } = segments(&bytes).unwrap().unwrap();
        let exif = exif.unwrap();
        assert_eq!(exif.start, header.len());
        assert_eq!(exif.end, scan);
        assert_eq!(
            Orientation::from_exif_chunk(&bytes[exif.start + 10..exif.end]),
            Some(Orientation::Rotate90),
        );
        assert_eq!(bytes[scan..], [&first[..], second].concat());
    }

    #[test]
    fn adds_orientation_to_existing_exif_and_refuses_mpf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.jpg");
        let cache = dir.path().join("undo");
        RgbImage::new(4, 3).save(&path).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let tiff = b"II\x2a\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x07\0\0\0\x1a\0\0\0\0\0\0\0Camera\0";
        let exif = [b"\xff\xe1\0\x29", EXIF, tiff].concat();
        bytes.splice(2..2, exif);
        let scan = segments(&bytes).unwrap().unwrap().scan;
        std::fs::write(&path, &bytes).unwrap();

        super::super::rotate_at(&path, true, &cache).unwrap();
        let rotated = std::fs::read(&path).unwrap();
        let Segments {
            scan: rotated_scan,
            exif,
            ..
        } = segments(&rotated).unwrap().unwrap();
        assert_eq!(rotated[rotated_scan..], bytes[scan..]);
        let exif = &rotated[exif.unwrap().start + 10..rotated_scan];
        assert_eq!(
            Orientation::from_exif_chunk(exif),
            Some(Orientation::Rotate90)
        );
        assert_eq!(&exif[26..33], b"Camera\0");
        let ifd = u32::from_le_bytes(exif[4..8].try_into().unwrap()) as usize;
        assert_eq!(&exif[ifd + 2..ifd + 14], &tiff[10..22]);

        bytes.splice(scan..scan, b"\xff\xe2\0\x06MPF\0".iter().copied());
        std::fs::write(&path, &bytes).unwrap();
        let error = super::super::rotate_at(&path, true, &cache).unwrap_err();
        assert!(error.to_string().contains("MPF"));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}
