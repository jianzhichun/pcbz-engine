//! A frame's pieces encoded (in parallel) into one payload, with the rectangles that locate them;
//! and whole frames as PNG for snapshots. JPEG and PNG come from the `image` crate already in the
//! tree (pure Rust); `turbojpeg` is the first new dependency if M3 asks for it.

use std::io::Cursor;

use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use rayon::prelude::*;

use crate::domain::codec::Piece;
use crate::domain::damage::Rect;
use crate::domain::wire::{Codec, FrameRect};

/// Encode `pieces` of `frame` (tight RGBA rows, `frame_w` px wide): the rectangles for the
/// frame message and the payload they index.
pub fn encode_pieces(frame: &[u8], frame_w: u32, pieces: &[Piece]) -> Result<(Vec<FrameRect>, Vec<u8>), String> {
    let encoded: Vec<(Vec<u8>, u32, u32)> = pieces.par_iter().map(|p| encode_piece(frame, frame_w, p)).collect::<Result<_, _>>()?;
    let mut payload = Vec::with_capacity(encoded.iter().map(|e| e.0.len()).sum());
    let mut rects = Vec::with_capacity(pieces.len());
    for (piece, (bytes, ew, eh)) in pieces.iter().zip(encoded) {
        let Rect { x, y, w, h } = piece.rect;
        rects.push(FrameRect { x, y, w, h, codec: piece.codec, ew, eh, offset: payload.len() as u32, length: bytes.len() as u32 });
        payload.extend_from_slice(&bytes);
    }
    Ok((rects, payload))
}

/// A whole frame as a PNG file's bytes.
pub fn png(frame: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut opaque = frame.to_vec();
    force_opaque(&mut opaque);
    png_bytes(&opaque, w, h)
}

/// One piece's bytes and the size of the image they hold (`ew`×`eh`: smaller for a draft).
fn encode_piece(frame: &[u8], frame_w: u32, piece: &Piece) -> Result<(Vec<u8>, u32, u32), String> {
    let r = piece.rect;
    match piece.codec {
        Codec::Rgba => {
            let mut rgba = crop(frame, frame_w, r, 4);
            force_opaque(&mut rgba);
            Ok((rgba, r.w, r.h))
        }
        Codec::Png => {
            let mut rgba = crop(frame, frame_w, r, 4);
            force_opaque(&mut rgba);
            Ok((png_bytes(&rgba, r.w, r.h)?, r.w, r.h))
        }
        Codec::Jpeg => {
            let (rgb, ew, eh) = shrink(crop(frame, frame_w, r, 3), r.w, r.h, piece.scale);
            let mut out = Cursor::new(Vec::with_capacity(rgb.len() / 8));
            // `image-0.25.10/src/codecs/jpeg/encoder.rs:398,479` (always 4:2:2).
            JpegEncoder::new_with_quality(&mut out, piece.quality)
                .encode(&rgb, ew, eh, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("jpeg: {e}"))?;
            Ok((out.into_inner(), ew, eh))
        }
    }
}

/// Tight RGB rows `w`×`h` made `1/scale` the size, each pixel the mean of the block it stands for
/// (the last row and column of blocks may be cut short).
fn shrink(rgb: Vec<u8>, w: u32, h: u32, scale: u32) -> (Vec<u8>, u32, u32) {
    if scale <= 1 {
        return (rgb, w, h);
    }
    let (s, w, h) = (scale as usize, w as usize, h as usize);
    let (ew, eh) = (w.div_ceil(s), h.div_ceil(s));
    let mut out = Vec::with_capacity(ew * eh * 3);
    for by in 0..eh {
        let rows = by * s..((by + 1) * s).min(h);
        for bx in 0..ew {
            let cols = bx * s..((bx + 1) * s).min(w);
            let mut sum = [0u32; 3];
            for y in rows.clone() {
                for x in cols.clone() {
                    let i = (y * w + x) * 3;
                    sum[0] += rgb[i] as u32;
                    sum[1] += rgb[i + 1] as u32;
                    sum[2] += rgb[i + 2] as u32;
                }
            }
            let n = (rows.len() * cols.len()) as u32;
            out.extend(sum.map(|c| ((c + n / 2) / n) as u8));
        }
    }
    (out, ew as u32, eh as u32)
}

fn png_bytes(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    // `image-0.25.10/src/codecs/png.rs:631`: fast deflate, as design §2.3 assumes.
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive)
        .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("png: {e}"))?;
    Ok(out.into_inner())
}

/// The pixels of `r` as tight rows of `channels` (4: RGBA, 3: RGB).
fn crop(frame: &[u8], frame_w: u32, r: Rect, channels: usize) -> Vec<u8> {
    let stride = frame_w as usize * 4;
    let mut out = Vec::with_capacity(r.w as usize * r.h as usize * channels);
    for y in r.y..r.y + r.h {
        let start = y as usize * stride + r.x as usize * 4;
        let row = frame.get(start..start + r.w as usize * 4).unwrap_or_default();
        if channels == 4 {
            out.extend_from_slice(row);
        } else {
            out.extend(row.as_chunks::<4>().0.iter().flat_map(|px| [px[0], px[1], px[2]]));
        }
    }
    out
}

/// The page draws rectangles over the last frame: every pixel is opaque (the UI covers the
/// whole pane; a compositor may leave alpha below 255 where it blended).
fn force_opaque(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_land_back_to_back_in_the_payload() {
        let (w, h) = (300u32, 300u32);
        let frame: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 7) as u8, 9, 0]).collect();
        let small = Rect { x: 1, y: 2, w: 3, h: 2 };
        let big = Rect { x: 0, y: 0, w: 300, h: 300 };
        let pieces = [
            Piece { rect: small, codec: Codec::Rgba, scale: 1, quality: 0 },
            Piece { rect: big, codec: Codec::Jpeg, scale: 1, quality: 80 },
            Piece { rect: big, codec: Codec::Png, scale: 1, quality: 0 },
        ];
        let (rects, payload) = encode_pieces(&frame, w, &pieces).unwrap();
        assert_eq!(rects[0].length, 3 * 2 * 4);
        let first_px = (2 * w + 1) as usize * 4;
        assert_eq!(&payload[..4], &[frame[first_px], frame[first_px + 1], 9, 255], "raw rows, alpha 255");
        assert_eq!(rects[1].offset, rects[0].length);
        assert_eq!(&payload[rects[1].offset as usize..][..2], &[0xFF, 0xD8], "a JPEG file");
        assert_eq!(&payload[rects[2].offset as usize + 1..][..3], b"PNG");
        assert_eq!(rects[2].offset + rects[2].length, payload.len() as u32);
    }

    #[test]
    fn a_draft_is_encoded_smaller_and_says_its_size() {
        let (w, h) = (301u32, 200u32);
        let frame: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, 40, 9, 255]).collect();
        let rect = Rect { x: 0, y: 0, w, h };
        let sharp = encode_pieces(&frame, w, &[Piece { rect, codec: Codec::Jpeg, scale: 1, quality: 80 }]).unwrap();
        let draft = encode_pieces(&frame, w, &[Piece { rect, codec: Codec::Jpeg, scale: 3, quality: 62 }]).unwrap();
        assert_eq!((draft.0[0].w, draft.0[0].h, draft.0[0].ew, draft.0[0].eh), (301, 200, 101, 67), "placed at full size, encoded a third");
        assert!(draft.1.len() * 4 < sharp.1.len(), "{} vs {}", draft.1.len(), sharp.1.len());
        let (px, ..) = shrink(vec![10, 20, 30, 30, 40, 50, 50, 60, 70, 70, 80, 90], 2, 2, 2);
        assert_eq!(px, vec![40, 50, 60], "the mean of the block");
    }
}
