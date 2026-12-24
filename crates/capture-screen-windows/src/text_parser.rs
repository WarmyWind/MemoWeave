//! Byte-only, local OCR fallback and versioned ING representation publication.
use crate::{text_diff::*, *};
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::{JobId, SourceKind};
use memoweave_ingestion::*;
use memoweave_model_gateway::*;
use sha2::{Digest, Sha256};
use std::{io::Cursor, sync::Arc};

#[derive(Clone)]
pub struct ParseFrame {
    pub operation_id: JobId,
    pub window: WindowSession,
    pub viewport: PixelRect,
    /// Image-relative crop. Only a proven, authorized image is supplied.
    pub region: Option<PixelRect>,
    /// Roles come from explicit app/user geometry, never OCR's guessed layout.
    pub regions: Vec<TextRegion>,
    pub display_scale: Option<f32>,
    pub document_zoom: Option<f32>,
}
pub type ScreenCommitGate = Arc<dyn Fn(JobId, &SourceRecord, &WindowSession) -> bool + Send + Sync>;
pub struct VisibleTextParser {
    ocr: Arc<dyn ModelProvider>,
}
impl VisibleTextParser {
    pub fn new(ocr: Arc<dyn ModelProvider>) -> Result<Self, ScreenError> {
        if ocr.capability() != Capability::Ocr {
            return Err(ScreenError::Invalid);
        }
        Ok(Self { ocr })
    }
    pub fn parse(
        &self,
        source: &SourceRecord,
        png: &[u8],
        frame: ParseFrame,
        trusted_uia: Vec<VisibleText>,
        live: &ScreenCommitGate,
    ) -> Result<ScreenTextDocument, ScreenError> {
        frame.window.validate()?;
        if source.kind != SourceKind::Screen
            || source.content_sha256 != format!("{:x}", Sha256::digest(png))
            || source.content_bytes != png.len() as u64
            || !frame.viewport.valid()
            || frame.regions.len() > 32
            || png.len() > 6 << 20
            || png.is_empty()
            || source.availability.image != Availability::Available
            || !live(frame.operation_id, source, &frame.window)
            || [frame.display_scale, frame.document_zoom]
                .iter()
                .flatten()
                .any(|x| !x.is_finite() || *x < 0.1 || *x > 10.0)
        {
            return Err(ScreenError::Revoked);
        }
        let (width, height, rgba) = decode_png(png)?;
        if frame.viewport.width != width || frame.viewport.height != height {
            return Err(ScreenError::Invalid);
        }
        let full = PixelRect {
            left: 0,
            top: 0,
            width,
            height,
        };
        let region = frame.region.unwrap_or(full);
        if !full.contains(&region) || frame.regions.iter().any(|x| !full.contains(&x.area)) {
            return Err(ScreenError::Invalid);
        }
        let mut document = ScreenTextDocument {
            schema_version: 1,
            parser_version: PARSER_VERSION.into(),
            operation_id: frame.operation_id,
            source: source.source.clone(),
            input_revision: source.revision.clone(),
            image_sha256: source.content_sha256.clone(),
            window: frame.window,
            viewport: frame.viewport,
            image_width: width,
            image_height: height,
            parsed_region: region,
            display_scale: frame.display_scale,
            document_zoom: frame.document_zoom,
            model_identity: None,
            blocks: vec![],
            gaps: vec![],
        };
        if region != full {
            document.gaps.push("outside_parsed_region_unknown".into());
        }
        if trusted_uia.len() > 2000 {
            return Err(ScreenError::Invalid);
        }
        for text in trusted_uia {
            if text.origin != VisibleTextOrigin::UiaVisibleRange
                || !frame.viewport.contains(&text.bounds)
                || text.text.trim().is_empty()
                || text.text.len() > 65536
            {
                return Err(ScreenError::Invalid);
            }
            let relative = PixelRect {
                left: text.bounds.left - frame.viewport.left,
                top: text.bounds.top - frame.viewport.top,
                width: text.bounds.width,
                height: text.bounds.height,
            };
            if !region.contains(&relative) {
                continue;
            }
            let x = relative.left as f32;
            let y = relative.top as f32;
            let right = x + relative.width as f32;
            let bottom = y + relative.height as f32;
            document.blocks.push(block(
                text.text,
                [[x, y], [right, y], [right, bottom], [x, bottom]],
                relative,
                &frame.regions,
                frame.viewport,
                VisibleTextOrigin::UiaVisibleRange,
                None,
            )?);
        }
        // Explicit geometry can prove that UIA returned window chrome only.
        // That is not usable document text: still try the authorized pixels.
        // Unknown regions stay unknown; app names or guessed layouts grant no
        // authority to discard text or read beyond the selected window.
        if !document.blocks.is_empty()
            && document.blocks.iter().all(|b| b.role == BlockRole::Chrome)
        {
            document.blocks.clear();
            document.gaps.push("uia_only_window_chrome".into());
        }
        let mut fallback_uia = Vec::new();
        if !document.blocks.is_empty()
            && crate::visual_utils::is_sparse_or_generic_uia(&document.blocks, region)
        {
            fallback_uia = std::mem::take(&mut document.blocks);
            document.gaps.push("uia_sparse_fallback_ocr".into());
        }
        if document.blocks.is_empty() {
            let image = if region == full {
                png.to_vec()
            } else {
                crop_png(&rgba, width, region)?
            };
            let request = InferenceRequest {
                schema_version: 1,
                request_id: frame.operation_id,
                capability: Capability::Ocr,
                model_identity: self.ocr.model_identity().into(),
                input_revision: source.revision.clone(),
                source: source.source.clone(),
                epochs: self.ocr.request_epochs(frame.operation_id, &source.epochs),
                use_scope: source.use_scope.clone(),
                input: InferenceInput::Image {
                    encoded_base64: STANDARD.encode(image),
                    mime_type: "image/png".into(),
                },
            };
            document.model_identity = Some(request.model_identity.clone());
            if !live(frame.operation_id, source, &document.window) {
                return Err(ScreenError::Revoked);
            }
            match self.ocr.infer(&request) {
                Ok(result) => {
                    if result.request_id != request.request_id
                        || result.model_identity != request.model_identity
                        || result.input_revision != request.input_revision
                        || result.epochs != request.epochs
                        || result.use_scope != request.use_scope
                    {
                        return Err(ScreenError::Revoked);
                    }
                    let InferenceOutput::Ocr {
                        lines,
                        image_width,
                        image_height,
                    } = result.output
                    else {
                        return Err(ScreenError::Invalid);
                    };
                    if image_width != region.width
                        || image_height != region.height
                        || lines.len() > 2000
                    {
                        return Err(ScreenError::Invalid);
                    }
                    for line in lines {
                        if line.text.trim().is_empty() {
                            continue;
                        }
                        if line.text.len() > 65536
                            || !line.score.is_finite()
                            || !(0.0..=1.0).contains(&line.score)
                            || line.quadrilateral.iter().flatten().any(|x| !x.is_finite())
                            || line.quadrilateral.iter().any(|p| {
                                p[0] < 0.0
                                    || p[1] < 0.0
                                    || p[0] > image_width as f32
                                    || p[1] > image_height as f32
                            })
                        {
                            return Err(ScreenError::Invalid);
                        }
                        let quad = line
                            .quadrilateral
                            .map(|p| [p[0] + region.left as f32, p[1] + region.top as f32]);
                        let left = quad
                            .iter()
                            .map(|p| p[0])
                            .fold(f32::INFINITY, f32::min)
                            .floor() as i32;
                        let top = quad
                            .iter()
                            .map(|p| p[1])
                            .fold(f32::INFINITY, f32::min)
                            .floor() as i32;
                        let right = quad.iter().map(|p| p[0]).fold(0., f32::max).ceil() as i32;
                        let bottom = quad.iter().map(|p| p[1]).fold(0., f32::max).ceil() as i32;
                        let bounds = PixelRect {
                            left,
                            top,
                            width: (right - left) as u32,
                            height: (bottom - top) as u32,
                        };
                        if !region.contains(&bounds) {
                            return Err(ScreenError::Invalid);
                        }
                        document.blocks.push(block(
                            line.text,
                            quad,
                            bounds,
                            &frame.regions,
                            frame.viewport,
                            VisibleTextOrigin::LocalOcr,
                            Some(line.score),
                        )?);
                    }
                }
                Err(_) => document.gaps.push("local_ocr_unavailable".into()),
            }
            if document.blocks.is_empty()
                && !document.gaps.iter().any(|g| g == "local_ocr_unavailable")
                && crate::visual_utils::mean_luminance(&rgba, width, region) < 70.0
                && live(frame.operation_id, source, &document.window)
                && let Ok(inv) = crate::visual_utils::invert_region_png(&rgba, width, region)
                && let Ok(retry) = self.ocr.infer(&InferenceRequest {
                    input: InferenceInput::Image {
                        encoded_base64: STANDARD.encode(inv),
                        mime_type: "image/png".into(),
                    },
                    ..request.clone()
                })
                && retry.request_id == request.request_id
                && retry.model_identity == request.model_identity
                && retry.input_revision == request.input_revision
                && retry.epochs == request.epochs
                && retry.use_scope == request.use_scope
                && let InferenceOutput::Ocr { lines, image_width, image_height } = retry.output
                && image_width == region.width
                && image_height == region.height
                && lines.len() <= 2000
            {
                for line in lines {
                    if let Ok(Some(b)) = build_ocr_block(line, region, &frame.regions, frame.viewport) {
                        document.blocks.push(b);
                    }
                }
            }
            if document.blocks.is_empty() && !fallback_uia.is_empty() {
                document.blocks = fallback_uia;
            }
            if !document.blocks.is_empty()
                && document.blocks.iter().all(|b| b.role == BlockRole::Chrome)
            {
                document.blocks.clear();
                document.gaps.push("ocr_only_window_chrome".into());
            }
            if document.blocks.is_empty() {
                document.gaps.push("no_visible_text_recognized".into());
            }
        }
        crate::visual_utils::sort_blocks_reading_order(&mut document.blocks);
        if document.blocks.iter().map(|b| b.text.len()).sum::<usize>() > 4 << 20 {
            return Err(ScreenError::Invalid);
        }
        if !live(frame.operation_id, source, &document.window) {
            return Err(ScreenError::Revoked);
        }
        Ok(document)
    }
    /// No implicit VLM or external provider fallback exists in this MVP parser.
    pub fn complex_layout_supported(&self) -> bool {
        false
    }
}

fn build_ocr_block(
    line: OcrLine,
    region: PixelRect,
    regions: &[TextRegion],
    viewport: PixelRect,
) -> Result<Option<TextBlock>, ScreenError> {
    if line.text.trim().is_empty() {
        return Ok(None);
    }
    if line.text.len() > 65536
        || !line.score.is_finite()
        || !(0.0..=1.0).contains(&line.score)
        || line.quadrilateral.iter().flatten().any(|x| !x.is_finite())
        || line.quadrilateral.iter().any(|p| {
            p[0] < 0.0 || p[1] < 0.0 || p[0] > region.width as f32 || p[1] > region.height as f32
        })
    {
        return Err(ScreenError::Invalid);
    }
    let quad = line
        .quadrilateral
        .map(|p| [p[0] + region.left as f32, p[1] + region.top as f32]);
    let left = quad.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min).floor() as i32;
    let top = quad.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min).floor() as i32;
    let right = quad.iter().map(|p| p[0]).fold(0., f32::max).ceil() as i32;
    let bottom = quad.iter().map(|p| p[1]).fold(0., f32::max).ceil() as i32;
    let bounds = PixelRect {
        left,
        top,
        width: (right - left).max(0) as u32,
        height: (bottom - top).max(0) as u32,
    };
    if !region.contains(&bounds) {
        return Err(ScreenError::Invalid);
    }
    block(
        line.text,
        quad,
        bounds,
        regions,
        viewport,
        VisibleTextOrigin::LocalOcr,
        Some(line.score),
    )
    .map(Some)
}

fn block(
    text: String,
    quadrilateral: [[f32; 2]; 4],
    bounds: PixelRect,
    regions: &[TextRegion],
    viewport: PixelRect,
    origin: VisibleTextOrigin,
    score: Option<f32>,
) -> Result<TextBlock, ScreenError> {
    let physical_bounds = PixelRect {
        left: viewport
            .left
            .checked_add(bounds.left)
            .ok_or(ScreenError::Invalid)?,
        top: viewport
            .top
            .checked_add(bounds.top)
            .ok_or(ScreenError::Invalid)?,
        width: bounds.width,
        height: bounds.height,
    };
    let matching: Vec<_> = regions
        .iter()
        .filter(|r| r.area.contains(&bounds))
        .collect();
    let role = if matching.len() == 1 {
        matching[0].role.clone()
    } else {
        BlockRole::Unknown
    };
    let mut value = TextBlock {
        block_hash: String::new(),
        text,
        quadrilateral,
        bounds,
        physical_bounds,
        origin,
        role,
        score,
    };
    value.seal();
    Ok(value)
}

pub fn publish_text(
    sources: &SourceStore,
    source: &SourceRecord,
    document: &ScreenTextDocument,
    live: &ScreenCommitGate,
) -> Result<SourceRecord, ScreenError> {
    if document.source != source.source
        || document.input_revision != source.revision
        || document.image_sha256 != source.content_sha256
        || !live(document.operation_id, source, &document.window)
    {
        return Err(ScreenError::Revoked);
    }
    let mut view = RepresentationView {
        source: source.source.clone(),
        revision: source.revision.clone(),
        units: document
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| ParsedUnit {
                unit: DocumentUnit::OcrLine {
                    line_zero_based: i as u32,
                },
                text: b.text.clone(),
                audio_range: None,
            })
            .collect(),
        gaps: document
            .gaps
            .iter()
            .map(|_| ParseGap {
                unit: None,
                audio_range: None,
                reason: UnavailableReason::ParseFailed,
            })
            .collect(),
        audio_layout: None,
        image_layout: Some(ImageLayout {
            width: document.image_width,
            height: document.image_height,
        }),
        extensions: vec![RepresentationExtension {
            namespace: "SCR.visible".into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: serde_json::to_value(document).map_err(|_| ScreenError::Invalid)?,
            dependencies: vec![],
        }],
    };
    // One frame is one visible observation. Keep all original line units and
    // boxes, plus an independently verifiable lossless text projection.
    let mut full = String::new();
    let mut spans = vec![];
    let mut offset = 0usize;
    for unit in &view.units {
        if !full.is_empty() {
            full.push('\n');
            offset += 1
        }
        let start = offset;
        full.push_str(&unit.text);
        offset += unit.text.chars().count();
        spans.push(serde_json::json!({"unit":unit.unit,"start_char":start,"end_char":offset}));
    }
    if !full.is_empty()
        && full.len() + view.units.iter().map(|u| u.text.len()).sum::<usize>() <= 4 << 20
    {
        let projection = serde_json::json!({"schema_version":1,"unit":DocumentUnit::Text,"sha256":format!("{:x}",Sha256::digest(full.as_bytes())),"line_spans":spans,"kind":"lossless_line_join"});
        view.units.push(ParsedUnit {
            unit: DocumentUnit::Text,
            text: full,
            audio_range: None,
        });
        view.extensions.push(RepresentationExtension {
            namespace: "SCR.text_projection".into(),
            schema_version: 1,
            artifact: TextArtifact::Excerpt,
            payload: projection,
            dependencies: vec![],
        });
    }
    sources
        .publish_representation_checked(
            &source.source,
            &source.revision,
            view,
            !document.gaps.is_empty(),
            |current| {
                current.availability.image == Availability::Available
                    && live(document.operation_id, current, &document.window)
            },
        )
        .map_err(|_| ScreenError::Revoked)
}

pub fn decode_png(png: &[u8]) -> Result<(u32, u32, Vec<u8>), ScreenError> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|_| ScreenError::Invalid)?;
    let info = reader.info();
    let (width, height) = (info.width, info.height);
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16_000_000 {
        return Err(ScreenError::Invalid);
    }
    let size = reader
        .output_buffer_size()
        .filter(|n| *n <= 64 << 20)
        .ok_or(ScreenError::Invalid)?;
    let mut data = vec![0; size];
    let output = reader
        .next_frame(&mut data)
        .map_err(|_| ScreenError::Invalid)?;
    data.truncate(output.buffer_size());
    let rgba = match output.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        _ => return Err(ScreenError::Invalid),
    };
    Ok((width, height, rgba))
}
fn crop_png(rgba: &[u8], width: u32, region: PixelRect) -> Result<Vec<u8>, ScreenError> {
    let mut cropped = Vec::with_capacity(region.width as usize * region.height as usize * 4);
    for y in region.top as usize..region.top as usize + region.height as usize {
        let at = (y * width as usize + region.left as usize) * 4;
        cropped.extend_from_slice(&rgba[at..at + region.width as usize * 4]);
    }
    let mut bytes = vec![];
    {
        let mut encoder = png::Encoder::new(&mut bytes, region.width, region.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .map_err(|_| ScreenError::Invalid)?
            .write_image_data(&cropped)
            .map_err(|_| ScreenError::Invalid)?;
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "text_parser_tests.rs"]
mod tests;
