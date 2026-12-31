use crate::model::MediaLayout;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use id3::{Tag, TagLike, Version};

const CACHE_XOR: u8 = 0xA3;
const MAX_M4A_HEADER: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug)]
struct BoxRef {
    kind: [u8; 4],
    start: usize,
    size: usize,
    header: usize,
}

fn make_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = 8usize.saturating_add(payload.len());
    let size = u32::try_from(size).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn parse_boxes(data: &[u8], start: usize, end: usize) -> Option<Vec<BoxRef>> {
    let mut boxes = Vec::new();
    let mut offset = start;
    while offset < end {
        if offset + 8 > end {
            return None;
        }
        let size32 = u32::from_be_bytes(data[offset..offset + 4].try_into().ok()?) as u64;
        let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().ok()?;
        let (size, header) = if size32 == 1 {
            if offset + 16 > end {
                return None;
            }
            (
                u64::from_be_bytes(data[offset + 8..offset + 16].try_into().ok()?),
                16,
            )
        } else if size32 == 0 {
            ((end - offset) as u64, 8)
        } else {
            (size32, 8)
        };
        let size = usize::try_from(size).ok()?;
        if size < header || offset.checked_add(size)? > end {
            return None;
        }
        boxes.push(BoxRef {
            kind,
            start: offset,
            size,
            header,
        });
        offset += size;
    }
    Some(boxes)
}

fn read_box_header(data: &[u8], offset: usize) -> Option<(u64, usize, [u8; 4])> {
    if offset + 8 > data.len() {
        return None;
    }
    let size32 = u32::from_be_bytes(data[offset..offset + 4].try_into().ok()?) as u64;
    let kind: [u8; 4] = data[offset + 4..offset + 8].try_into().ok()?;
    let (size, header) = if size32 == 1 {
        if offset + 16 > data.len() {
            return None;
        }
        (
            u64::from_be_bytes(data[offset + 8..offset + 16].try_into().ok()?),
            16,
        )
    } else if size32 == 0 {
        ((data.len() - offset) as u64, 8)
    } else {
        (size32, 8)
    };
    Some((size, header, kind))
}

pub fn id3_total_from_header(header: &[u8]) -> Option<u64> {
    if header.len() < 10 {
        return None;
    }
    if &header[..3] != b"ID3" {
        return Some(0);
    }
    let size = ((header[6] as u64 & 0x7f) << 21)
        | ((header[7] as u64 & 0x7f) << 14)
        | ((header[8] as u64 & 0x7f) << 7)
        | (header[9] as u64 & 0x7f);
    let footer = header[3] == 4 && (header[5] & 0x10) != 0;
    Some(10 + size + if footer { 10 } else { 0 })
}

pub fn build_id3_tag(title: &str, artists: &str, album: &str) -> Option<Vec<u8>> {
    let mut tag = Tag::new();
    if !title.is_empty() {
        tag.set_title(title);
    }
    if !artists.is_empty() {
        tag.set_artist(artists);
    }
    if !album.is_empty() {
        tag.set_album(album);
    }
    let mut bytes = Vec::new();
    tag.write_to(&mut bytes, Version::Id3v23).ok()?;
    Some(bytes)
}

pub fn tag_mp3(
    title: &str,
    artists: &str,
    album: &str,
    original_size: u64,
    original_tag_total: u64,
) -> Option<MediaLayout> {
    if original_tag_total > original_size {
        return None;
    }
    let prefix = build_id3_tag(title, artists, album)?;
    let virtual_size = original_size
        .checked_sub(original_tag_total)?
        .checked_add(prefix.len() as u64)?;
    Some(MediaLayout {
        prefix,
        source_start: original_tag_total,
        original_size,
        virtual_size,
    })
}

pub fn read_cached_id3_total(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; 10];
    file.read_exact(&mut header).ok()?;
    for byte in &mut header {
        *byte ^= CACHE_XOR;
    }
    id3_total_from_header(&header)
}

fn data_atom(value: &str) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8 + value.len());
    payload.extend_from_slice(&1u32.to_be_bytes()); // UTF-8
    payload.extend_from_slice(&0u32.to_be_bytes()); // locale
    payload.extend_from_slice(value.as_bytes());
    make_box(b"data", &payload)
}

fn item_atom(kind: &[u8; 4], value: &str) -> Vec<u8> {
    make_box(kind, &data_atom(value))
}

fn build_ilst(title: &str, artists: &str, album: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    if !title.is_empty() {
        payload.extend_from_slice(&item_atom(b"\xA9nam", title));
    }
    if !artists.is_empty() {
        payload.extend_from_slice(&item_atom(b"\xA9ART", artists));
    }
    if !album.is_empty() {
        payload.extend_from_slice(&item_atom(b"\xA9alb", album));
    }
    make_box(b"ilst", &payload)
}

fn build_meta(
    udta: Option<&[u8]>,
    meta_ref: Option<BoxRef>,
    title: &str,
    artists: &str,
    album: &str,
) -> Option<Vec<u8>> {
    let ilst = build_ilst(title, artists, album);
    let mut payload = Vec::new();
    if let (Some(udta), Some(meta)) = (udta, meta_ref) {
        let meta_bytes = &udta[meta.start..meta.start + meta.size];
        if meta_bytes.len() < meta.header + 4 {
            return None;
        }
        payload.extend_from_slice(&meta_bytes[meta.header..meta.header + 4]);
        let children = parse_boxes(meta_bytes, meta.header + 4, meta_bytes.len())?;
        for child in children {
            if child.kind != *b"ilst" {
                payload.extend_from_slice(&meta_bytes[child.start..child.start + child.size]);
            }
        }
        payload.extend_from_slice(&ilst);
    } else {
        payload.extend_from_slice(&[0, 0, 0, 0]);
        let mut handler = Vec::new();
        handler.extend_from_slice(&[0, 0, 0, 0]);
        handler.extend_from_slice(&[0, 0, 0, 0]);
        handler.extend_from_slice(b"mdir");
        handler.extend_from_slice(&[0; 12]);
        handler.push(0);
        payload.extend_from_slice(&make_box(b"hdlr", &handler));
        payload.extend_from_slice(&ilst);
    }
    Some(make_box(b"meta", &payload))
}

fn build_udta(
    moov: &[u8],
    udta_ref: Option<BoxRef>,
    title: &str,
    artists: &str,
    album: &str,
) -> Option<Vec<u8>> {
    let mut payload = Vec::new();
    let mut meta_ref = None;
    if let Some(udta) = udta_ref {
        let udta_bytes = &moov[udta.start..udta.start + udta.size];
        let children = parse_boxes(udta_bytes, udta.header, udta_bytes.len())?;
        for child in children {
            if child.kind == *b"meta" {
                meta_ref = Some(child);
            } else {
                payload.extend_from_slice(&udta_bytes[child.start..child.start + child.size]);
            }
        }
        if let Some(new_meta) = build_meta(Some(udta_bytes), meta_ref, title, artists, album) {
            payload.extend_from_slice(&new_meta);
        } else {
            let new_meta = build_meta(None, None, title, artists, album)?;
            payload.extend_from_slice(&new_meta);
        }
    } else {
        let new_meta = build_meta(None, None, title, artists, album)?;
        payload.extend_from_slice(&new_meta);
    }
    Some(make_box(b"udta", &payload))
}

fn build_moov(
    moov: &[u8],
    title: &str,
    artists: &str,
    album: &str,
) -> Option<Vec<u8>> {
    let children = parse_boxes(moov, 8, moov.len())?;
    let udta = children.iter().copied().find(|child| child.kind == *b"udta");
    let new_udta = build_udta(moov, udta, title, artists, album)?;
    let mut payload = Vec::new();
    for child in children {
        if child.kind != *b"udta" {
            payload.extend_from_slice(&moov[child.start..child.start + child.size]);
        }
    }
    payload.extend_from_slice(&new_udta);
    Some(make_box(b"moov", &payload))
}

fn adjust_chunk_offsets(
    data: &mut [u8],
    start: usize,
    end: usize,
    delta: i64,
) -> Option<()> {
    if delta == 0 {
        return Some(());
    }
    let boxes = parse_boxes(data, start, end)?;
    for child in boxes {
        match &child.kind {
            b"stco" => {
                let count_start = child.start + child.header + 4;
                if count_start + 4 > child.start + child.size {
                    return None;
                }
                let count =
                    u32::from_be_bytes(data[count_start..count_start + 4].try_into().ok()?)
                        as usize;
                let entries_start = count_start + 4;
                if entries_start + count * 4 > child.start + child.size {
                    return None;
                }
                for index in 0..count {
                    let at = entries_start + index * 4;
                    let old = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as i64;
                    let new = old.checked_add(delta)?;
                    if new < 0 || new > u32::MAX as i64 {
                        return None;
                    }
                    data[at..at + 4].copy_from_slice(&(new as u32).to_be_bytes());
                }
            }
            b"co64" => {
                let count_start = child.start + child.header + 4;
                if count_start + 4 > child.start + child.size {
                    return None;
                }
                let count =
                    u32::from_be_bytes(data[count_start..count_start + 4].try_into().ok()?)
                        as usize;
                let entries_start = count_start + 4;
                if entries_start + count * 8 > child.start + child.size {
                    return None;
                }
                for index in 0..count {
                    let at = entries_start + index * 8;
                    let old = u64::from_be_bytes(data[at..at + 8].try_into().ok()?) as i64;
                    let new = old.checked_add(delta)?;
                    if new < 0 {
                        return None;
                    }
                    data[at..at + 8].copy_from_slice(&(new as u64).to_be_bytes());
                }
            }
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" | b"edts"
            | b"dinf" => {
                adjust_chunk_offsets(data, child.start + child.header, child.start + child.size, delta)?;
            }
            b"meta" => {
                adjust_chunk_offsets(
                    data,
                    child.start + child.header + 4,
                    child.start + child.size,
                    delta,
                )?;
            }
            _ => {}
        }
    }
    Some(())
}

fn find_moov_before_mdat(data: &[u8]) -> Option<BoxRef> {
    let mut offset = 0usize;
    let mut moov = None;
    while offset + 8 <= data.len() {
        let (size, header, kind) = read_box_header(data, offset)?;
        if kind == *b"mdat" {
            return moov;
        }
        let size = usize::try_from(size).ok()?;
        if size < header || offset.checked_add(size)? > data.len() {
            return None;
        }
        if kind == *b"moov" {
            moov = Some(BoxRef {
                kind,
                start: offset,
                size,
                header,
            });
        }
        offset += size;
    }
    None
}

pub fn tag_m4a(
    path: &Path,
    title: &str,
    artists: &str,
    album: &str,
) -> Option<MediaLayout> {
    let original_size = std::fs::metadata(path).ok()?.len();
    let read_len = usize::try_from(original_size.min(MAX_M4A_HEADER as u64)).ok()?;
    if read_len < 16 {
        return None;
    }
    let mut raw = vec![0u8; read_len];
    let mut file = File::open(path).ok()?;
    let mut read = 0usize;
    while read < raw.len() {
        let got = file.read(&mut raw[read..]).ok()?;
        if got == 0 {
            break;
        }
        read += got;
    }
    raw.truncate(read);
    for byte in &mut raw {
        *byte ^= CACHE_XOR;
    }
    let moov = find_moov_before_mdat(&raw)?;
    let old_moov = raw.get(moov.start..moov.start + moov.size)?;
    let new_moov = build_moov(old_moov, title, artists, album)?;
    if new_moov.len() == old_moov.len() {
        return None;
    }
    let delta = new_moov.len() as i64 - old_moov.len() as i64;
    let mut new_moov = new_moov;
    let new_moov_len = new_moov.len();
    adjust_chunk_offsets(&mut new_moov, 8, new_moov_len, delta)?;
    let mut prefix = Vec::with_capacity(moov.start + new_moov.len());
    prefix.extend_from_slice(&raw[..moov.start]);
    prefix.extend_from_slice(&new_moov);
    let virtual_size = i128::from(original_size) + i128::from(delta);
    let virtual_size = u64::try_from(virtual_size).ok()?;
    Some(MediaLayout {
        prefix,
        source_start: (moov.start + moov.size) as u64,
        original_size,
        virtual_size,
    })
}
