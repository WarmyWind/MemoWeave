//! Reading-order sorting, sparse-UIA fallback check, dark-mode inversion,
//! perceptual dHash, text similarity, and bounded PNG downsampling.
use crate::{PixelRect, ScreenError, text_diff::TextBlock, text_parser::decode_png};
use std::collections::BTreeMap;

const GENERIC_UIA_LABELS: &[&str] = &[
    "slide",
    "幻灯片",
    "document",
    "文档",
    "canvas",
    "page",
    "页面",
    "loading",
    "加载中",
    "minimize",
    "maximize",
    "restore",
    "close",
    "最小化",
    "最大化",
    "关闭",
    "chrome legacy window",
    "pane",
    "desktop",
    "powerpoint",
    "wps",
    "wps office",
    "microsoft powerpoint",
    "edit",
];

/// Returns true when UIA text looks sparse or generic on a real window viewport
/// (e.g. PowerPoint slides, WPS PDF, canvas/charts) so OCR should still run.
pub fn is_sparse_or_generic_uia(blocks: &[TextBlock], region: PixelRect) -> bool {
    if blocks.is_empty() {
        return false;
    }
    let all_generic = blocks.iter().all(|b| {
        let norm = b.text.trim().to_ascii_lowercase();
        norm.chars().filter(|c| !c.is_whitespace()).count() <= 1
            || GENERIC_UIA_LABELS.iter().any(|g| norm == *g)
    });
    if all_generic && blocks.len() <= 8 {
        return true;
    }
    if region.width < 320 || region.height < 240 {
        return false;
    }
    let chars: usize = blocks
        .iter()
        .map(|b| b.text.chars().filter(|c| !c.is_whitespace()).count())
        .sum();
    let text_area: u64 = blocks
        .iter()
        .map(|b| u64::from(b.bounds.width) * u64::from(b.bounds.height))
        .sum();
    let region_area = (u64::from(region.width) * u64::from(region.height)).max(1);
    chars < 20 && text_area.saturating_mul(50) < region_area
}

/// Top-to-bottom row clustering with adaptive vertical tolerance, then left-to-right.
pub fn sort_blocks_reading_order(blocks: &mut [TextBlock]) {
    if blocks.len() <= 1 {
        return;
    }
    let mut indices: Vec<usize> = (0..blocks.len()).collect();
    indices.sort_by_key(|&i| (blocks[i].bounds.top, blocks[i].bounds.left));
    let mut rows: Vec<(f32, f32, Vec<usize>)> = Vec::new();
    for idx in indices {
        let b = &blocks[idx].bounds;
        let h = b.height.max(1) as f32;
        let cy = b.top as f32 + h * 0.5;
        if let Some((row_cy, row_h, items)) = rows.last_mut() {
            let tol = (row_h.min(h) * 0.45).max(4.0);
            if (cy - *row_cy).abs() <= tol {
                let n = items.len() as f32;
                *row_cy = (*row_cy * n + cy) / (n + 1.0);
                *row_h = (*row_h * n + h) / (n + 1.0);
                items.push(idx);
                continue;
            }
        }
        rows.push((cy, h, vec![idx]));
    }
    let mut ordered = Vec::with_capacity(blocks.len());
    for (_, _, mut items) in rows {
        items.sort_by_key(|&i| (blocks[i].bounds.left, blocks[i].bounds.top));
        ordered.extend(items);
    }
    let snapshot: Vec<TextBlock> = blocks.to_vec();
    for (dst, src) in ordered.into_iter().enumerate() {
        blocks[dst] = snapshot[src].clone();
    }
}

pub fn mean_luminance(rgba: &[u8], width: u32, region: PixelRect) -> f32 {
    let step_x = (region.width / 32).max(1) as usize;
    let step_y = (region.height / 32).max(1) as usize;
    let w = width as usize;
    let mut sum = 0.0_f64;
    let mut count = 0u64;
    let y0 = region.top.max(0) as usize;
    let x0 = region.left.max(0) as usize;
    let y1 = y0 + region.height as usize;
    let x1 = x0 + region.width as usize;
    for y in (y0..y1).step_by(step_y) {
        for x in (x0..x1).step_by(step_x) {
            let i = (y * w + x) * 4;
            if i + 2 < rgba.len() {
                let l = 0.299 * f64::from(rgba[i])
                    + 0.587 * f64::from(rgba[i + 1])
                    + 0.114 * f64::from(rgba[i + 2]);
                sum += l;
                count += 1;
            }
        }
    }
    if count == 0 { 255.0 } else { (sum / count as f64) as f32 }
}

pub fn invert_region_png(rgba: &[u8], width: u32, region: PixelRect) -> Result<Vec<u8>, ScreenError> {
    let rw = region.width as usize;
    let rh = region.height as usize;
    let mut rgb = Vec::with_capacity(rw * rh * 3);
    for y in 0..rh {
        let sy = region.top as usize + y;
        for x in 0..rw {
            let i = (sy * width as usize + region.left as usize + x) * 4;
            rgb.push(255 - rgba[i]);
            rgb.push(255 - rgba[i + 1]);
            rgb.push(255 - rgba[i + 2]);
        }
    }
    encode_rgb_png(&rgb, region.width, region.height)
}

fn encode_rgb_png(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, ScreenError> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.write_header()
            .map_err(|_| ScreenError::Invalid)?
            .write_image_data(rgb)
            .map_err(|_| ScreenError::Invalid)?;
    }
    Ok(out)
}

/// Downsamples an encoded PNG to at most `max_width` pixels wide using bilinear sampling.
pub fn downsample_png_if_needed(
    png_bytes: &[u8],
    max_width: u32,
) -> Result<(Vec<u8>, u32, u32), ScreenError> {
    let (w, h, rgba) = decode_png(png_bytes)?;
    let max_w = max_width.max(64);
    let (dw, dh) = if w <= max_w {
        (w, h)
    } else {
        let nh = ((u64::from(h) * u64::from(max_w)) / u64::from(w)).max(1) as u32;
        (max_w, nh)
    };
    let mut rgb = Vec::with_capacity(dw as usize * dh as usize * 3);
    for y in 0..dh {
        let sy = (u64::from(y) * u64::from(h) / u64::from(dh)).min(u64::from(h - 1)) as usize;
        for x in 0..dw {
            let sx = (u64::from(x) * u64::from(w) / u64::from(dw)).min(u64::from(w - 1)) as usize;
            let i = (sy * w as usize + sx) * 4;
            rgb.push(rgba[i]);
            rgb.push(rgba[i + 1]);
            rgb.push(rgba[i + 2]);
        }
    }
    Ok((encode_rgb_png(&rgb, dw, dh)?, dw, dh))
}

/// 64-bit grayscale difference hash (9x8 grid) for static-frame deduplication.
pub fn dhash_64(rgba: &[u8], width: u32, height: u32) -> u64 {
    if width == 0 || height == 0 {
        return 0;
    }
    let mut grid = [0u16; 72];
    for gy in 0..8usize {
        let sy = (gy * height as usize / 8).min(height as usize - 1);
        for gx in 0..9usize {
            let sx = (gx * width as usize / 9).min(width as usize - 1);
            let i = (sy * width as usize + sx) * 4;
            grid[gy * 9 + gx] =
                (u16::from(rgba[i]) * 30 + u16::from(rgba[i + 1]) * 59 + u16::from(rgba[i + 2]) * 11)
                    / 100;
        }
    }
    let mut hash = 0u64;
    let mut bit = 0u32;
    for gy in 0..8usize {
        for gx in 0..8usize {
            if grid[gy * 9 + gx] > grid[gy * 9 + gx + 1] {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

pub fn dhash_png(png_bytes: &[u8]) -> Result<u64, ScreenError> {
    let (w, h, rgba) = decode_png(png_bytes)?;
    Ok(dhash_64(&rgba, w, h))
}

pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Character bigram Dice similarity on whitespace-collapsed lowercased text (CJK + Latin).
pub fn normalized_text_similarity(a: &str, b: &str) -> f32 {
    let norm = |s: &str| -> Vec<char> {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let ca = norm(a);
    let cb = norm(b);
    if ca.is_empty() && cb.is_empty() {
        return 1.0;
    }
    if ca.is_empty() || cb.is_empty() {
        return 0.0;
    }
    if ca.len() == 1 || cb.len() == 1 {
        return if ca == cb { 1.0 } else { 0.0 };
    }
    let mut counts: BTreeMap<(char, char), usize> = BTreeMap::new();
    for w in ca.windows(2) {
        *counts.entry((w[0], w[1])).or_default() += 1;
    }
    let mut overlap = 0usize;
    for w in cb.windows(2) {
        if let Some(c) = counts.get_mut(&(w[0], w[1]))
            && *c > 0
        {
            *c -= 1;
            overlap += 1;
        }
    }
    (2.0 * overlap as f32) / ((ca.len() - 1 + cb.len() - 1) as f32)
}

fn is_caption_glyph(c: char) -> bool {
    matches!(c, '口' | '□' | '▢' | '×' | '✕' | '✖' | '—' | '–' | '─' | '-' | '_' | '一' | 'x' | 'X' | '＋' | '+' | '⬜' | '☐' | '🗕' | '🗖' | '🗗')
}

/// Drops isolated Win32 window caption glyph rows (e.g. `— □ ×` / `口` / `×`),
/// trims trailing caption-button clusters on the first line, and drops a duplicate
/// leading line that repeats `window_title`.
pub fn clean_ocr_caption_lines(text: &str, window_title: Option<&str>) -> String {
    let norm_title = window_title
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty());
    let mut out: Vec<String> = Vec::new();
    let mut dropped_title = false;
    for raw in text.lines() {
        let mut line = raw.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let non_ws: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
        if !non_ws.is_empty() && non_ws.len() <= 5 && non_ws.iter().all(|&c| is_caption_glyph(c)) {
            continue;
        }
        if out.is_empty() {
            // Strip trailing whitespace-separated caption glyph tokens (e.g. "Title — □ ×").
            let mut tokens: Vec<&str> = line.split_whitespace().collect();
            let mut stripped = 0usize;
            while let Some(last) = tokens.last() {
                if last.chars().count() <= 3 && last.chars().all(is_caption_glyph) {
                    tokens.pop();
                    stripped += 1;
                } else {
                    break;
                }
            }
            if stripped >= 2 && !tokens.is_empty() {
                line = tokens.join(" ");
            }
            if !dropped_title
                && let Some(ref nt) = norm_title
                && line.trim().to_ascii_lowercase() == *nt
            {
                dropped_title = true;
                continue;
            }
        }
        out.push(line);
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{VisibleTextOrigin, text_diff::BlockRole};

    fn mk_block(text: &str, left: i32, top: i32, width: u32, height: u32) -> TextBlock {
        let b = PixelRect { left, top, width, height };
        TextBlock {
            block_hash: String::new(),
            text: text.into(),
            quadrilateral: [[0.0; 2]; 4],
            bounds: b,
            physical_bounds: b,
            origin: VisibleTextOrigin::LocalOcr,
            role: BlockRole::Unknown,
            score: Some(0.95),
        }
    }

    #[test]
    fn reading_order_clusters_slightly_jittered_rows_left_to_right() {
        let mut blocks = vec![
            mk_block("Row1-Right", 300, 99, 100, 20),
            mk_block("Row1-Left", 10, 101, 100, 20),
            mk_block("Row2-Left", 10, 140, 100, 20),
        ];
        sort_blocks_reading_order(&mut blocks);
        let texts: Vec<_> = blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, vec!["Row1-Left", "Row1-Right", "Row2-Left"]);
    }

    #[test]
    fn sparse_and_generic_uia_detected_without_flagging_dense_small_frames() {
        let small = PixelRect { left: 0, top: 0, width: 100, height: 80 };
        let dense = vec![mk_block("只看见这句话 42", 10, 10, 70, 20)];
        assert!(!is_sparse_or_generic_uia(&dense, small));

        let large = PixelRect { left: 0, top: 0, width: 1920, height: 1080 };
        let sparse = vec![mk_block("Slide 1", 10, 10, 40, 16)];
        assert!(is_sparse_or_generic_uia(&sparse, large));

        let generic = vec![mk_block("幻灯片", 0, 0, 80, 30)];
        assert!(is_sparse_or_generic_uia(&generic, small));
    }

    #[test]
    fn dhash_and_text_similarity_distinguish_static_vs_changed() {
        let mut a = vec![0u8; 32 * 32 * 4];
        for y in 0..32 {
            for x in 0..32 {
                let v = (x * 8) as u8;
                let i = (y * 32 + x) * 4;
                a[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let mut b = a.clone();
        for y in 0..32 {
            for x in 0..32 {
                let v = ((31 - x) * 8) as u8;
                let i = (y * 32 + x) * 4;
                b[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        assert_eq!(hamming_distance(dhash_64(&a, 32, 32), dhash_64(&a, 32, 32)), 0);
        assert!(hamming_distance(dhash_64(&a, 32, 32), dhash_64(&b, 32, 32)) >= 48);
        assert!(normalized_text_similarity("今天讨论Q4项目进度", "今天讨论 Q4 项目进度") > 0.99);
        assert!(normalized_text_similarity("项目架构评审", "午餐菜单推荐") < 0.2);
    }

    #[test]
    fn downsample_clamps_wide_png_and_preserves_aspect() {
        let mut raw = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut raw, 2560, 1440);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&vec![128; 2560 * 1440 * 4])
                .unwrap();
        }
        let (out, w, h) = downsample_png_if_needed(&raw, 1280).unwrap();
        assert_eq!((w, h), (1280, 720));
        assert!(out.starts_with(b"\x89PNG"));
    }

    #[test]
    fn clean_ocr_caption_lines_strips_win32_glyphs_and_duplicate_title() {
        let raw = "灯塔计划Q4 — □ ×\n口 ×\n负责人：林知微\n-\n预算：120万元";
        let cleaned = clean_ocr_caption_lines(raw, Some("灯塔计划Q4"));
        assert_eq!(cleaned, "负责人：林知微\n预算：120万元");
        let kept = clean_ocr_caption_lines("普通标题\n一二三四五六", Some("别的窗口"));
        assert_eq!(kept, "普通标题\n一二三四五六");
    }
}
