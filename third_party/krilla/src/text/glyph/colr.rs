use skrifa::color::{Brush, ColorPainter, ColorStop, CompositeMode};
use skrifa::outline::DrawSettings;
use skrifa::raw::tables::colr::{Colr, Paint};
use skrifa::raw::types::BoundingBox;
use skrifa::raw::{ReadError, TableProvider};
use skrifa::MetadataProvider;
use tiny_skia_path::{Path, PathBuilder};

use crate::geom::Transform;
use crate::graphics::blend::BlendMode;
use crate::graphics::color::rgb;
use crate::graphics::mask::{Mask, MaskType};
use crate::graphics::paint::{
    Fill, FillRule, LinearGradient, RadialGradient, SpreadMethod, Stop, SweepGradient,
};
use crate::num::NormalizedF32;
use crate::surface::Surface;
use crate::text::outline::OutlineBuilder;
use crate::text::Font;
use crate::text::GlyphId;

pub(crate) fn has_colr_data(font: &Font, glyph: GlyphId) -> bool {
    font.font_ref()
        .color_glyphs()
        .get(glyph.to_skrifa())
        .is_some()
}

/// Draw a COLR-based glyph on a surface.
pub(crate) fn draw_glyph(
    font: Font,
    context_color: rgb::Color,
    glyph: GlyphId,
    surface: &mut Surface,
) -> Option<()> {
    // Drawing COLR glyphs is a bit tricky, because it's possible that an error
    // occurs while we are drawing, in which case we cannot revert it anymore since
    // we already drew the instructions onto the surface. Because of this, we first
    // convert the glyph into a more accessible bytecode representation and only
    // if that succeeds do we iterate over the bytecode to draw onto the canvas.

    let colr_glyphs = font.font_ref().color_glyphs();
    let colr_glyph = colr_glyphs.get(glyph.to_skrifa())?;

    // Folio: a glyph of more paints is drawn as its outline.
    // Refused or not, it counts toward the document's limit.
    if surface.sc.colr_work >= MAX_WORK {
        return None;
    }
    let paints = paints(&font, glyph);
    surface.sc.colr_work += paints.unwrap_or(MAX_PAINTS);
    paints?;

    let mut colr_canvas = ColrBuilder::new(font.clone(), context_color);
    let painted = colr_glyph.paint(font.location_ref(), &mut colr_canvas);
    surface.sc.colr_work += colr_canvas.segments;
    painted.ok()?;
    let instructions = colr_canvas.finish()?;

    surface.push_transform(&Transform::from_scale(1.0, -1.0));
    interpret(instructions, surface);
    surface.pop();

    Some(())
}

/// Folio: the paints a colour glyph may visit, layers counted with them, as
/// in Folio's copy of ttf-parser. Layers that name one another multiply, so
/// a small font can ask for more paints than any build finishes, and
/// skrifa bounds only how deeply they nest.
const MAX_PAINTS: usize = 10_000;

/// Folio: how deeply paints may nest: skrifa's own limit.
const MAX_DEPTH: usize = 64;

/// Folio: the path segments a colour glyph may draw and clip with, each
/// counted as often as it is used, since every fill writes its outlines.
const MAX_SEGMENTS: usize = 1 << 20;

/// Folio: the paints and path segments that a document's colour glyphs may
/// take together, each glyph and colour once however often it is set; the
/// glyphs after that are drawn as their outlines.
const MAX_WORK: usize = 1 << 22;

/// Folio: the paints that painting a glyph visits, or `None` when they are
/// more than [`MAX_PAINTS`]. What cannot be read counts as nothing; skrifa
/// refuses the glyph for it.
fn paints(font: &Font, glyph: GlyphId) -> Option<usize> {
    let Ok(colr) = font.font_ref().colr() else {
        return Some(0);
    };
    let glyph = glyph.to_skrifa();
    let mut left = MAX_PAINTS;
    match colr.v1_base_glyph(glyph) {
        Ok(Some((paint, _))) => count_paints(&colr, &paint, MAX_DEPTH, &mut left)?,
        _ => {
            if let Ok(Some(layers)) = colr.v0_base_glyph(glyph) {
                left = left.checked_sub(layers.len())?;
            }
        }
    }
    Some(MAX_PAINTS - left)
}

/// Folio: takes the paints that `paint` visits from `left`; `None` when
/// they do not fit or nest too deeply.
fn count_paints(colr: &Colr, paint: &Paint, depth: usize, left: &mut usize) -> Option<()> {
    *left = left.checked_sub(1)?;
    let depth = depth.checked_sub(1)?;
    let child = match paint {
        Paint::ColrLayers(layers) => {
            let first = layers.first_layer_index() as usize;
            for index in first..first + layers.num_layers() as usize {
                *left = left.checked_sub(1)?;
                if let Ok((layer, _)) = colr.v1_layer(index) {
                    count_paints(colr, &layer, depth, left)?;
                }
            }
            return Some(());
        }
        Paint::ColrGlyph(base) => {
            if let Ok(Some((paint, _))) = colr.v1_base_glyph(base.glyph_id().into()) {
                count_paints(colr, &paint, depth, left)?;
            }
            return Some(());
        }
        Paint::Composite(composite) => {
            if let Ok(backdrop) = composite.backdrop_paint() {
                count_paints(colr, &backdrop, depth, left)?;
            }
            composite.source_paint()
        }
        Paint::Solid(_) | Paint::VarSolid(_) => return Some(()),
        Paint::LinearGradient(p) => return count_stops(p.color_line().map(|l| l.num_stops()), left),
        Paint::VarLinearGradient(p) => {
            return count_stops(p.color_line().map(|l| l.num_stops()), left)
        }
        Paint::RadialGradient(p) => return count_stops(p.color_line().map(|l| l.num_stops()), left),
        Paint::VarRadialGradient(p) => {
            return count_stops(p.color_line().map(|l| l.num_stops()), left)
        }
        Paint::SweepGradient(p) => return count_stops(p.color_line().map(|l| l.num_stops()), left),
        Paint::VarSweepGradient(p) => {
            return count_stops(p.color_line().map(|l| l.num_stops()), left)
        }
        // skrifa visits what a glyph is filled with to see whether it is a
        // plain fill, and again when it is not, at each level.
        Paint::Glyph(p) => {
            if let Some(child) = p.paint().ok().filter(|p| !is_plain_fill(p)) {
                count_paints(colr, &child, depth, left)?;
            }
            p.paint()
        }
        // Every other paint transforms one.
        paint => return count_paints(colr, &transformed(paint)?, depth, left),
    };
    match child {
        Ok(child) => count_paints(colr, &child, depth, left),
        Err(_) => Some(()),
    }
}

/// Folio: whether a paint is a colour or a gradient, transformed or not,
/// which skrifa fills an outline with in one visit.
fn is_plain_fill(paint: &Paint) -> bool {
    let mut paint = paint.clone();
    for _ in 0..MAX_DEPTH {
        match transformed(&paint) {
            Some(child) => paint = child,
            None => break,
        }
    }
    matches!(
        paint,
        Paint::Solid(_)
            | Paint::VarSolid(_)
            | Paint::LinearGradient(_)
            | Paint::VarLinearGradient(_)
            | Paint::RadialGradient(_)
            | Paint::VarRadialGradient(_)
            | Paint::SweepGradient(_)
            | Paint::VarSweepGradient(_)
    )
}

/// Folio: the paint that a transform is of; `None` for other paints and one
/// that cannot be read.
fn transformed<'a>(paint: &Paint<'a>) -> Option<Paint<'a>> {
    match paint {
        Paint::Transform(p) => p.paint(),
        Paint::VarTransform(p) => p.paint(),
        Paint::Translate(p) => p.paint(),
        Paint::VarTranslate(p) => p.paint(),
        Paint::Scale(p) => p.paint(),
        Paint::VarScale(p) => p.paint(),
        Paint::ScaleAroundCenter(p) => p.paint(),
        Paint::VarScaleAroundCenter(p) => p.paint(),
        Paint::ScaleUniform(p) => p.paint(),
        Paint::VarScaleUniform(p) => p.paint(),
        Paint::ScaleUniformAroundCenter(p) => p.paint(),
        Paint::VarScaleUniformAroundCenter(p) => p.paint(),
        Paint::Rotate(p) => p.paint(),
        Paint::VarRotate(p) => p.paint(),
        Paint::RotateAroundCenter(p) => p.paint(),
        Paint::VarRotateAroundCenter(p) => p.paint(),
        Paint::Skew(p) => p.paint(),
        Paint::VarSkew(p) => p.paint(),
        Paint::SkewAroundCenter(p) => p.paint(),
        Paint::VarSkewAroundCenter(p) => p.paint(),
        _ => return None,
    }
    .ok()
}

/// Folio: takes a gradient's stops from `left`, sixteen for a paint.
fn count_stops(stops: Result<u16, ReadError>, left: &mut usize) -> Option<()> {
    *left = left.checked_sub(usize::from(stops.unwrap_or(0)) / 16)?;
    Some(())
}

// Interpret the glyph bytecode
fn interpret(instructions: Vec<Instruction>, surface: &mut Surface) {
    for instruction in instructions {
        match instruction {
            Instruction::Layer(mode, instructions) => {
                let blend = mode.to_blend_mode().unwrap_or(BlendMode::Normal);
                surface.push_blend_mode(blend);
                surface.push_isolated();
                interpret(instructions, surface);
                surface.pop();
                surface.pop();
            }
            Instruction::Composite {
                source,
                mode,
                backdrop,
            } => interpret_composite(source, mode, backdrop, surface),
            Instruction::Filled(fill, mut clips) => {
                let filled = clips.split_off(clips.len() - 1);

                let num_clips = clips.len();
                for path in clips {
                    surface.push_clip_path(&crate::geom::Path(path), &FillRule::NonZero);
                }

                let old_fill = surface.get_fill().cloned();
                let old_stroke = surface.get_stroke().cloned();

                surface.set_fill(Some(*fill));
                surface.set_stroke(None);

                surface.draw_path(&crate::geom::Path(filled[0].clone()));

                surface.set_fill(old_fill);
                surface.set_stroke(old_stroke);

                for _ in 0..num_clips {
                    surface.pop();
                }
            }
        }
    }
}

fn interpret_composite(
    source: Vec<Instruction>,
    mode: CompositeMode,
    backdrop: Vec<Instruction>,
    surface: &mut Surface,
) {
    match mode {
        CompositeMode::Clear => {}
        CompositeMode::Src => {
            surface.push_isolated();
            interpret(source, surface);
            surface.pop();
        }
        CompositeMode::Dest => {
            surface.push_isolated();
            interpret(backdrop, surface);
            surface.pop();
        }
        CompositeMode::SrcOver => {
            surface.push_isolated();
            interpret(backdrop, surface);
            interpret(source, surface);
            surface.pop();
        }
        CompositeMode::DestOver => {
            surface.push_isolated();
            interpret(source, surface);
            interpret(backdrop, surface);
            surface.pop();
        }
        CompositeMode::SrcIn => interpret_masked(source, backdrop, surface),
        CompositeMode::DestIn => interpret_masked(backdrop, source, surface),
        _ => {
            let Some(blend) = mode.to_blend_mode() else {
                surface.push_isolated();
                interpret(backdrop, surface);
                interpret(source, surface);
                surface.pop();
                return;
            };

            surface.push_isolated();
            interpret(backdrop, surface);
            surface.push_blend_mode(blend);
            surface.push_isolated();
            interpret(source, surface);
            surface.pop();
            surface.pop();
            surface.pop();
        }
    }
}

fn interpret_masked(visible: Vec<Instruction>, mask: Vec<Instruction>, surface: &mut Surface) {
    let mask_stream = {
        let mut builder = surface.stream_builder();
        let mut mask_surface = builder.surface();
        interpret(mask, &mut mask_surface);
        mask_surface.finish();
        builder.finish()
    };

    surface.push_mask(Mask::new(mask_stream, MaskType::Alpha));
    interpret(visible, surface);
    surface.pop();
}

/// The context necessary for creating the bytecode of a COLR-based glyph.
struct ColrBuilder {
    font: Font,
    context_color: rgb::Color,
    clips: Vec<Vec<Path>>,
    stack: Vec<Vec<Instruction>>,
    layers: Vec<CompositeMode>,
    transforms: Vec<Transform>,
    error: bool,
    /// Folio: the path segments used so far, at most [`MAX_SEGMENTS`].
    segments: usize,
}

/// A bytecode instruction for drawing a COLR glyph.
enum Instruction {
    Layer(CompositeMode, Vec<Instruction>),
    Composite {
        source: Vec<Instruction>,
        mode: CompositeMode,
        backdrop: Vec<Instruction>,
    },
    Filled(Box<Fill>, Vec<Path>),
}

trait CompositeModeExt {
    fn to_blend_mode(self) -> Option<BlendMode>;
}

impl CompositeModeExt for CompositeMode {
    fn to_blend_mode(self) -> Option<BlendMode> {
        match self {
            CompositeMode::SrcOver => Some(BlendMode::Normal),
            CompositeMode::Screen => Some(BlendMode::Screen),
            CompositeMode::Overlay => Some(BlendMode::Overlay),
            CompositeMode::Darken => Some(BlendMode::Darken),
            CompositeMode::Lighten => Some(BlendMode::Lighten),
            CompositeMode::ColorDodge => Some(BlendMode::ColorDodge),
            CompositeMode::ColorBurn => Some(BlendMode::ColorBurn),
            CompositeMode::HardLight => Some(BlendMode::HardLight),
            CompositeMode::SoftLight => Some(BlendMode::SoftLight),
            CompositeMode::Difference => Some(BlendMode::Difference),
            CompositeMode::Exclusion => Some(BlendMode::Exclusion),
            CompositeMode::Multiply => Some(BlendMode::Multiply),
            CompositeMode::HslHue => Some(BlendMode::Hue),
            CompositeMode::HslColor => Some(BlendMode::Color),
            CompositeMode::HslLuminosity => Some(BlendMode::Luminosity),
            CompositeMode::HslSaturation => Some(BlendMode::Saturation),
            _ => None,
        }
    }
}

impl ColrBuilder {
    pub fn new(font: Font, context_color: rgb::Color) -> Self {
        Self {
            font,
            context_color,
            stack: vec![vec![]],
            transforms: vec![Transform::identity()],
            clips: vec![vec![]],
            layers: vec![],
            error: false,
            segments: 0,
        }
    }

    pub fn finish(mut self) -> Option<Vec<Instruction>> {
        if self.error {
            return None;
        } else if let Some(instructions) = self.stack.pop() {
            return Some(instructions);
        }

        None
    }
}

impl ColrBuilder {
    /// Folio: counts the segments of the paths in use, and gives the glyph
    /// up when there are too many. Whether it is still being painted.
    fn count_segments(&mut self) -> bool {
        let used: usize = self.clips.last().map_or(0, |c| c.iter().map(Path::len).sum());
        self.add_segments(used)
    }

    /// Folio: counts segments that are read or painted.
    fn add_segments(&mut self, count: usize) -> bool {
        // After an error nothing is read or painted.
        if self.error {
            return false;
        }
        self.segments = self.segments.saturating_add(count);
        self.error |= self.segments > MAX_SEGMENTS;
        !self.error
    }

    fn palette_index_to_color(
        &self,
        palette_index: u16,
        alpha: f32,
    ) -> Option<(rgb::Color, NormalizedF32)> {
        if palette_index != u16::MAX {
            let color = self
                .font
                .font_ref()
                .cpal()
                .ok()?
                .color_records_array()?
                .ok()?
                // Folio: a font may name a colour its palette does not have.
                .get(palette_index as usize)?;

            Some((
                rgb::Color::new(color.red, color.green, color.blue),
                NormalizedF32::new(alpha * color.alpha as f32 / 255.0)?,
            ))
        } else {
            Some((self.context_color, NormalizedF32::new(alpha)?))
        }
    }

    fn stops(&self, stops: &[ColorStop]) -> Option<Vec<Stop>> {
        let mut converted_stops = vec![];

        for stop in stops {
            let (color, alpha) = self.palette_index_to_color(stop.palette_index, stop.alpha)?;

            converted_stops.push(Stop {
                offset: NormalizedF32::new(stop.offset)?,
                color: color.into(),
                opacity: alpha,
            })
        }

        Some(converted_stops)
    }
}

trait ExtendExt {
    fn to_spread_method(&self) -> SpreadMethod;
}

impl ExtendExt for skrifa::color::Extend {
    fn to_spread_method(&self) -> SpreadMethod {
        match self {
            skrifa::color::Extend::Pad => SpreadMethod::Pad,
            skrifa::color::Extend::Repeat => SpreadMethod::Repeat,
            skrifa::color::Extend::Reflect => SpreadMethod::Reflect,
            skrifa::color::Extend::Unknown => SpreadMethod::Pad,
        }
    }
}

impl ColorPainter for ColrBuilder {
    fn push_transform(&mut self, transform: skrifa::color::Transform) {
        let Some(last_transform) = self.transforms.last() else {
            self.error = true;
            return;
        };

        let new_transform = last_transform.pre_concat(Transform::from_row(
            transform.xx,
            transform.yx,
            transform.xy,
            transform.yy,
            transform.dx,
            transform.dy,
        ));
        self.transforms.push(new_transform);
    }

    fn pop_transform(&mut self) {
        let Some(_) = self.transforms.pop() else {
            self.error = true;
            return;
        };
    }

    fn push_clip_glyph(&mut self, glyph_id: skrifa::GlyphId) {
        // Folio: a glyph with an error is not painted.
        if !self.count_segments() {
            return;
        }

        let Some(mut old) = self.clips.last().cloned() else {
            self.error = true;
            return;
        };

        let mut glyph_builder = OutlineBuilder::new();
        let outline_glyphs = self.font.outline_glyphs();
        let Some(outline_glyph) = outline_glyphs.get(glyph_id) else {
            self.error = true;
            return;
        };

        let Ok(_) = outline_glyph.draw(
            DrawSettings::unhinted(skrifa::instance::Size::unscaled(), self.font.location_ref()),
            &mut glyph_builder,
        ) else {
            self.error = true;
            return;
        };

        let Some(path) = glyph_builder
            .finish()
            .and_then(|p| p.transform(self.transforms.last()?.to_tsp()))
        else {
            self.error = true;
            return;
        };

        // Folio: an outline counts even where nothing fills it.
        if !self.add_segments(path.len()) {
            return;
        }
        old.push(path);

        self.clips.push(old);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        // Folio: a glyph with an error is not painted.
        if !self.count_segments() {
            return;
        }

        let Some(mut old) = self.clips.last().cloned() else {
            self.error = true;
            return;
        };

        let mut path_builder = PathBuilder::new();
        path_builder.move_to(clip_box.x_min, clip_box.y_min);
        path_builder.line_to(clip_box.x_min, clip_box.y_max);
        path_builder.line_to(clip_box.x_max, clip_box.y_max);
        path_builder.line_to(clip_box.x_max, clip_box.y_min);
        path_builder.close();

        let Some(path) = path_builder
            .finish()
            .and_then(|p| p.transform(self.transforms.last()?.to_tsp()))
        else {
            self.error = true;
            return;
        };
        old.push(path);

        self.clips.push(old);
    }

    fn pop_clip(&mut self) {
        let Some(_) = self.clips.pop() else {
            self.error = true;
            return;
        };
    }

    fn fill(&mut self, brush: Brush<'_>) {
        // Folio: a glyph with an error is not painted.
        if !self.count_segments() {
            return;
        }

        if let Some(fill) = match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let (color, alpha) = match self.palette_index_to_color(palette_index, alpha) {
                    Some(c) => c,
                    None => {
                        self.error = true;
                        return;
                    }
                };
                Some(Fill {
                    paint: color.into(),
                    opacity: alpha,
                    rule: Default::default(),
                })
            }
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                let stops = match self.stops(color_stops) {
                    Some(s) => s,
                    None => {
                        self.error = true;
                        return;
                    }
                };

                let Some(transform) = self.transforms.last().copied() else {
                    self.error = true;
                    return;
                };

                let linear = LinearGradient {
                    x1: p0.x,
                    y1: p0.y,
                    x2: p1.x,
                    y2: p1.y,
                    stops,
                    spread_method: extend.to_spread_method(),
                    transform,
                    anti_alias: false,
                };

                Some(Fill {
                    paint: linear.into(),
                    opacity: NormalizedF32::ONE,
                    rule: Default::default(),
                })
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                let stops = match self.stops(color_stops) {
                    Some(s) => s,
                    None => {
                        self.error = true;
                        return;
                    }
                };

                let Some(transform) = self.transforms.last().copied() else {
                    self.error = true;
                    return;
                };

                let radial = RadialGradient {
                    fx: c0.x,
                    fy: c0.y,
                    fr: r0,
                    cx: c1.x,
                    cy: c1.y,
                    cr: r1,
                    stops,
                    spread_method: extend.to_spread_method(),
                    transform,
                    anti_alias: false,
                };

                Some(Fill {
                    paint: radial.into(),
                    opacity: NormalizedF32::ONE,
                    rule: Default::default(),
                })
            }
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                let stops = match self.stops(color_stops) {
                    Some(s) => s,
                    None => {
                        self.error = true;
                        return;
                    }
                };

                let Some(mut transform) = self.transforms.last().copied() else {
                    self.error = true;
                    return;
                };

                // krilla sweep gradients go in a different direction than COLR, so we need
                // to invert y-axis.

                transform = transform.pre_concat(Transform::from_scale(1.0, -1.0));

                let sweep = SweepGradient {
                    cx: c0.x,
                    cy: -c0.y,
                    start_angle,
                    end_angle,
                    stops,
                    spread_method: extend.to_spread_method(),
                    transform,
                    anti_alias: false,
                };

                Some(Fill {
                    paint: sweep.into(),
                    opacity: NormalizedF32::ONE,
                    rule: Default::default(),
                })
            }
        } {
            // The proper implementation would be to apply all clip paths and then draw the
            // whole "visible" area with the fill. However, this seems to produce artifacts in
            // Google Chrome when zooming. So instead, what we do is that we apply all clip paths except
            // for the last one, and the last one we use to actually perform the fill.
            // Folio: a fill outside every clip has no outline to draw.
            let Some(clips) = self
                .clips
                .last()
                .filter(|paths| !paths.is_empty())
                .map(|paths| paths.to_vec())
            else {
                self.error = true;
                return;
            };

            let Some(stack) = self.stack.last_mut() else {
                self.error = true;
                return;
            };

            stack.push(Instruction::Filled(Box::new(fill), clips));
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        self.layers.push(composite_mode);
        self.stack.push(vec![]);
    }

    fn pop_layer(&mut self) {
        let (Some(composite), Some(mut instructions)) = (self.layers.pop(), self.stack.pop())
        else {
            self.error = true;
            return;
        };

        let Some(stack) = self.stack.last_mut() else {
            self.error = true;
            return;
        };

        // See the skrifa code to see how it handles composite operations.
        // https://github.com/googlefonts/fontations/blob/fd0178ce4ea48301a7f06b35a6fce9879c102292/skrifa/src/color/traversal.rs#L566-L593
        // Everything is wrapped in a `SrcOver` base layer.
        if composite == CompositeMode::SrcOver {
            if let Some(Instruction::Layer(_, _)) = instructions.last() {
                let Some(Instruction::Layer(mode, source)) = instructions.pop() else {
                    unreachable!();
                };
                stack.push(Instruction::Composite {
                    source,
                    mode,
                    backdrop: instructions,
                });
                return;
            }
        }

        stack.push(Instruction::Layer(composite, instructions));
    }
}
