use super::colour::bin_factor;
use super::preview::{fit_box, load_embedded_preview};
use super::probe::preview_reason;
use super::{Arc, CameraColourModel, DcpProfile, DenoiseSpec, Filter, HIGHLIGHT_CLIP, Orientation, Rgb32f, SourceInfo, fit};
use crate::media::RawDecode;

/// Decode a file into a linear Rec.2020 image no larger than `max_edge`, oriented.
///
/// Runs on a rayon worker: its many short parallel loops then start on the worker's own queue
/// instead of each one waking the pool from outside and waiting for it (which costs more than the
/// loops themselves when the machine is busy).
pub fn load_bytes(bytes: &[u8], max_edge: usize) -> Result<(Rgb32f, SourceInfo), String> {
    load_bytes_decoded(bytes, max_edge, RawDecode::default())
}

/// [`load_bytes`] developing a raw file with an imported camera profile (`dcp`) in place of its own colour model.
pub fn load_bytes_with(bytes: &[u8], max_edge: usize, dcp: Option<&DcpProfile>) -> Result<(Rgb32f, SourceInfo), String> {
    load_bytes_decoded(bytes, max_edge, RawDecode { dcp, ..RawDecode::default() })
}

/// [`load_bytes`] decoding a raw file as `with` says.
pub fn load_bytes_decoded(bytes: &[u8], max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo), String> {
    rayon::scope(|_| load_bytes_now(std::borrow::Cow::Borrowed(bytes), max_edge, None, false, with, None).map(|(img, _, info, _)| (img, info)))
}

/// (LightCraft Classic) [`load_bytes`] with the Camera Raw base taking exposure `ev` whatever its camera's sources say
/// (the JPEG estimate measures a frame this way, [`crate::exposure_estimate`]). The exposure is passed down, not kept
/// per thread: the decode runs on rayon's workers, which may also be decoding other photos meanwhile.
pub(crate) fn load_bytes_at_exposure(bytes: &[u8], max_edge: usize, ev: f64) -> Result<(Rgb32f, SourceInfo), String> {
    rayon::scope(|_| {
        load_bytes_now(std::borrow::Cow::Borrowed(bytes), max_edge, None, false, RawDecode::default(), Some(ev)).map(|(img, _, info, _)| (img, info))
    })
}

/// [`load_bytes`] taking the file's bytes: a raw file's bytes are freed as soon as it is decoded
/// (less memory held while it is developed).
pub fn load_vec(bytes: Vec<u8>, max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo), String> {
    rayon::scope(move |_| load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, None, false, with, None).map(|(img, _, info, _)| (img, info)))
}

/// [`load_vec`] for a thumbnail: a DNG that keeps reduced-resolution copies of its raw image (Lightroom's HDR and
/// panorama merges) develops the smallest that covers `max_edge` instead of the whole image. The flag says whether
/// it did: such a picture is not the full image, and an export never renders from it.
pub fn load_vec_reduced(bytes: Vec<u8>, max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo, bool), String> {
    rayon::scope(move |_| {
        load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, None, true, with, None).map(|(img, _, info, reduced)| (img, info, reduced))
    })
}

/// [`load_vec`] for a photo whose profile is a measured look (`lightcraft_pipeline::looks`): a camera with looks
/// is developed with its starting colour's matrix alone, and the finishing stage applies the rest. Other files
/// decode as [`load_vec`] does.
pub fn load_vec_for_look(bytes: Vec<u8>, max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo), String> {
    load_vec(bytes, max_edge, RawDecode { for_look: true, ..with })
}

/// [`load_vec`] that also develops the photo's cached denoised picture (`spec`) from the same decode: the plain
/// picture, the denoised one (`None` when it cannot be read or does not fit this raw: the plain one is then all
/// there is) and the source facts. Both pictures are the same size.
pub fn load_vec_pair(
    bytes: Vec<u8>,
    max_edge: usize,
    spec: &DenoiseSpec,
    with: RawDecode<'_>,
) -> Result<(Rgb32f, Option<Rgb32f>, SourceInfo), String> {
    rayon::scope(move |_| {
        load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, Some(spec), false, with, None).map(|(img, twin, info, _)| (img, twin, info))
    })
}

/// The denoised camera RGB of `raw` from its cached product, as the plain development would have it: the default
/// crop, and `factor` × `factor` blocks averaged into one pixel when the plain one was binned. Unbinned twins are
/// already RGB (cell-protected by the product), so highlight reconstruction on them is value-based; binned twins
/// still share the block clip mask with the plain development. `None` when the product is missing, damaged, made
/// from something else or not the size of this raw's active area.
fn denoised_camera_rgb(raw: &lightcraft_raw::RawImage, spec: &DenoiseSpec, factor: usize) -> Option<Rgb32f> {
    use lightcraft_denoise::product::{self, Window};
    let a = raw.active_area;
    let header = product::read_header_at(&spec.product).ok()?;
    if header.key != spec.key || (header.width, header.height) != (a.width, a.height) {
        return None;
    }
    if raw.opcodes.list3.is_empty() {
        let c = raw.develop_crop(a.width, a.height);
        let window = Window { x: c.x, y: c.y, width: c.width, height: c.height };
        product::read_window(&spec.product, &spec.key, Some(window), factor, None).ok()
    } else {
        // (the plain development is not binned either when the file has opcodes of this kind: `factor` is 1)
        let whole = product::read(&spec.product, &spec.key, 1).ok()?;
        Some(raw.finish_demosaiced(whole))
    }
}

/// A decoded picture: the plain one, the denoised twin (when asked for and readable), the source facts, and whether it
/// was developed from a smaller copy of the raw image the file keeps.
pub(super) type Loaded = (Rgb32f, Option<Rgb32f>, SourceInfo, bool);

/// How a raw of a camera with measured looks relates to its camera colour ([`lightcraft_pipeline::looks::CameraRgb`]):
/// the decode multiplies the developed camera RGB (black 0, the file's white level 1) by `t.wb`, the starting
/// colour's matrix and the baseline exposure. The looks were measured on camera RGB white-balanced with the file's
/// own multipliers (green 1) and scaled so 1 is the sensor's full range (the white level is the top of the data when
/// the frame is clipped, a little below full range), so the matrix recorded here takes that camera RGB to the decoded
/// pixels. `for_look`: the decode leaves the starting colour's hue/saturation table out.
/// `None` without the file's multipliers.
fn look_camera_rgb(
    raw: &lightcraft_raw::RawImage,
    t: &lightcraft_raw::color::CameraTransform,
    look: Option<&crate::camera_preview::CameraLook>,
    model: String,
    dynamic_range: Option<u32>,
    for_look: bool,
) -> Option<lightcraft_pipeline::looks::CameraRgb> {
    let own = raw.wb_multipliers.filter(|m| m.iter().all(|v| v.is_finite() && *v > 0.0))?;
    let full = ((1u32 << raw.bits.clamp(1, 16)) - 1) as f32;
    let black = raw.black.mean();
    let (white, top) = (raw.white_at(0) - black, full - black);
    if !(white > 0.0 && top > 0.0) {
        return None;
    }
    // camera RGB as the looks take it = own ⊙ developed · white / top; decoded = gain · M · (t.wb ⊙ developed)
    let k = 2f64.powf(t.baseline_exposure) * f64::from(top / white);
    let wb = std::array::from_fn::<f64, 3, _>(|i| f64::from(t.wb[i] / own[i]));
    let m = look.map_or(t.matrix, |l| l.matrix.mul(&t.matrix)).mul(&lightcraft_color::Mat3::diag(wb[0], wb[1], wb[2]));
    let matrix = lightcraft_color::Mat3(m.0.map(|r| r.map(|v| v * k))).to_f32();
    let hue_sat = look.and_then(|l| l.hue_sat.clone()).map(std::sync::Arc::new);
    Some(lightcraft_pipeline::looks::CameraRgb {
        model,
        matrix,
        deferred: for_look,
        hue_sat,
        exposure: dynamic_range.map_or(1.0, |dr| dr as f32 / 100.0),
    })
}

/// Decode `bytes` into the picture the pipeline takes, with its denoised twin when `denoise` asks for one;
/// `with.for_look`: a camera with measured looks leaves its starting colour's hue/saturation table to the finishing
/// stage ([`lightcraft_pipeline::looks::CameraRgb::deferred`]).
fn load_bytes_now(
    bytes: std::borrow::Cow<'_, [u8]>,
    max_edge: usize,
    denoise: Option<&DenoiseSpec>,
    allow_reduced: bool,
    with: RawDecode<'_>,
    forced_exposure: Option<f64>,
) -> Result<Loaded, String> {
    // (a denoised photo's twin needs the full mosaic)
    match prepare(bytes, max_edge, allow_reduced && denoise.is_none(), with, forced_exposure)? {
        Prepared::Done(loaded) => Ok(*loaded),
        Prepared::Raw(raw) => develop_prepared(Arc::new(*raw), max_edge, denoise),
    }
}

/// What a raw decode learns before it develops pixels at any size: the decoded mosaic (outlier photosites replaced, the
/// lens opcodes the pipeline applies taken out, an imported or Camera Raw profile's colour tags on it) and the colour
/// facts fitted to it. It is the same whatever size the file is then developed at ([`develop_prepared`]), so one
/// serves every size of the photo ([`super::shared`]); none of it changes while it is developed.
pub(super) struct PreparedRaw {
    raw: lightcraft_raw::RawImage,
    /// A camera with measured looks (upstream's `camera_looks`): its model, and the dynamic range the shot was
    /// developed at ([`look_camera_rgb`]).
    look_model: Option<String>,
    dynamic_range: Option<u32>,
    /// Decoded for a measured look (`RawDecode::for_look`).
    for_look: bool,
    adobe: Option<CameraRawBase>,
    /// An imported camera profile, or Camera Raw's, develops the file.
    has_dcp: bool,
    lens: Option<lightcraft_develop::EmbeddedLens>,
    kept_tone: Option<lightcraft_pipeline::tone::CameraTone>,
    scale: WbScaleOf,
    xy: lightcraft_color::Xy,
    t: lightcraft_raw::color::CameraTransform,
    camera_look: Option<crate::camera_preview::CameraLook>,
    mattes: Option<Arc<lightcraft_pipeline::masks::Mattes>>,
    /// An edited DNG whose preview fit was skipped (`camera_preview::starting_colour_for_photo`).
    edited_dng_preview: bool,
    /// Whether the camera profile that develops the file (imported, or Camera Raw's) has a tone curve of its own;
    /// `None` without one.
    dcp_has_curve: Option<bool>,
    /// Decoded from a smaller copy of the raw image that the file keeps ([`crate::media::ReducedLoader`]).
    pub(super) reduced: bool,
}

impl PreparedRaw {
    /// Bytes its mosaic holds.
    pub(super) fn bytes(&self) -> usize {
        match &self.raw.data {
            lightcraft_raw::RawData::U16(v) => v.len().saturating_mul(2),
            lightcraft_raw::RawData::F32(v) => v.len().saturating_mul(4),
        }
    }

    /// The file is a DNG, which may keep smaller copies of its raw image (a thumbnail would develop one of those).
    pub(super) fn is_dng(&self) -> bool {
        self.raw.format == lightcraft_raw::RawFormat::Dng
    }
}

/// [`prepare`]'s answer: a raw ready to develop at any size, or a picture already made (a rendered file, or the embedded
/// preview of a raw variant that can't be decoded yet).
pub(super) enum Prepared {
    Raw(Box<PreparedRaw>),
    Done(Box<Loaded>),
}

/// The first half of [`load_bytes_now`]: everything before pixels are developed at `max_edge`. `max_edge` only
/// matters for a file that is not a raw (its picture is made here, fitted to it) and for `allow_reduced` (a
/// thumbnail of a DNG that keeps smaller copies of its raw image).
pub(super) fn prepare(
    bytes: std::borrow::Cow<'_, [u8]>,
    max_edge: usize,
    allow_reduced: bool,
    with: RawDecode<'_>,
    forced_exposure: Option<f64>,
) -> Result<Prepared, String> {
    let (dcp, for_look) = (with.dcp, with.for_look);
    if lightcraft_raw::probe(&bytes).is_some() {
        // a thumbnail (`allow_reduced`, never an export) of a DNG that keeps smaller copies of its raw image
        // (Lightroom's merges) develops the smallest that covers it
        let reduced = (allow_reduced && max_edge < usize::MAX)
            .then(|| lightcraft_raw::decode_reduced(&bytes, max_edge).ok().flatten())
            .flatten();
        let used_reduced = reduced.is_some();
        let decoded = match reduced {
            Some(r) => Ok(r),
            None => lightcraft_raw::decode(&bytes),
        };
        let mut raw = match decoded.map_err(|e| preview_reason(&bytes, e)) {
            Ok(r) => r,
            Err(Ok(why)) => {
                // show the camera's embedded JPEG (rendered, not raw) until the variant is supported
                return load_embedded_preview(&bytes, max_edge)
                    .map(|(img, info)| Prepared::Done(Box::new((img, None, info, false))))
                    .ok_or_else(|| super::probe::no_preview_error(&why));
            }
            Err(Err(e)) => return Err(e),
        };
        // LightCraft Classic: a camera Camera Raw's rendering was measured for is developed as Camera Raw develops it
        // (Adobe Standard's colour, Adobe's exposure, the Adobe Color look, Lightroom's tone chain), not from a look
        // fitted to the camera's JPEG
        let adobe = if dcp.is_none() { camera_raw_base(&mut raw, &bytes, forced_exposure) } else { None };
        let dcp = adobe.as_ref().map(|a| &*a.profile).or(dcp);
        // single outlier photosites, replaced in the mosaic before anything is developed from it (#1345)
        if with.outliers {
            let t = web_time::Instant::now();
            let n = raw.suppress_hot_pixels_with(super::hot_pixel_limit());
            if lightcraft_pipeline::profiling() {
                eprintln!("[profile] raw outliers: {n} photosites replaced in {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            }
        }
        // Embedded lens corrections are applied by the pipeline ("Enable Profile Corrections"), not baked in
        // (removed before the camera look's binned sensor proxy too, which needs an empty `OpcodeList3`).
        let info = raw.info();
        let lens = crate::lens_profiles::for_raw(&info, || lightcraft_meta::extract(&bytes));
        // the camera look is fitted with the profile the render applies: one chosen by hand over one looked up here, as a
        // looked-up one would be (the share its camera JPEG shows); a file's own correction is what that JPEG shows, so
        // it stays (issue #1049)
        let fitted = match (lens, with.lens) {
            (Some(own), _) if own.source == lightcraft_develop::LensSource::File => Some(own),
            (_, Some(chosen)) => Some(*chosen),
            (lens, None) => lens,
        };
        // (the camera look still pairs the sensor with the camera JPEG through the warp the camera applied to it)
        let lens_geometry = crate::camera_preview::lens_geometry(&raw.opcodes.list3);
        // A DNG's preview already has its lens opcodes applied. Keep them for its single tone fit,
        // then remove them again: the rendered source leaves those corrections to the pipeline.
        let dng_lens_ops = (raw.format == lightcraft_raw::RawFormat::Dng && raw.opcodes.list3.iter().any(|op| op.is_lens_correction()))
            .then(|| raw.opcodes.list3.clone());
        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
        // A camera profile without a tone curve of its own (most chart-made ones: a matrix, maybe a hue/saturation map)
        // keeps the contrast the photo has without it: the file's own DNG tone curve, else the tone of the look fitted
        // to its camera JPEG. (A chart pins colour, not a rendering: its curve would be a choice, and this one is the
        // camera's.)
        let kept_tone = match dcp {
            Some(p) if adobe.is_none() && p.color.profile.tone_curve.is_none() => raw.color.profile.tone_curve.as_ref().and_then(dng_tone_curve).or_else(|| {
                let own = raw.color.clone();
                // the same proxy as the starting colour's fit below: the DNG's lens opcodes back in, no embedded lens
                // (fitted with the file's baseline exposure on, as this profile's render keeps it: `applied_to` adds it)
                let tone = with_dng_lens_ops(&mut raw, dng_lens_ops.as_ref(), fitted.as_ref(), list3, |raw, embedded| {
                    crate::camera_preview::starting_colour_at_file_gain(raw, &bytes, lens_geometry.as_ref(), embedded)
                })
                .2
                .map(|look| look.tone);
                raw.color = own;
                tone
            }),
            _ => None,
        };
        // An imported camera profile replaces the file's colour model (its matrices and look; the shot's white stays), so
        // the starting colour and the white balance scale below come from it, not from a fitted or built-in look.
        // (the white balance stays on the scale the file and its camera give, the one the catalog's
        // `Photo::relative_wb` and the quick previews use: a profile's matrices must not turn a relative white balance
        // into Kelvin, which would read existing edits as absolute temperatures)
        let own_scale = dcp.map(|_| WbScaleOf::new(raw.format, &raw.color, raw.wb_multipliers, &raw.metadata));
        if let Some(p) = dcp {
            // (Camera Raw's base keeps the unit's calibration it read for the profile's matrices: `camera_raw_white`)
            let calibration = raw.color.camera_calibration;
            raw.color = p.applied_to(&raw.color);
            if adobe.is_some() {
                raw.color.camera_calibration = calibration;
            }
        }
        if let Some(a) = &adobe {
            raw.color.baseline_exposure += a.exposure;
        }
        // Which scale white balance is edited on, and the as-shot white on it, from the file's own colour tags or
        // the camera's measured matrices (`Photo::relative_wb` decides the same from the catalog's camera)
        let scale = WbScaleOf::new(raw.format, &raw.color, raw.wb_multipliers, &raw.metadata);
        let scale = match &own_scale {
            Some(own) => scale.keeping_classification_of(own).own_colour_only(),
            None => scale,
        };
        // the source's segmentation mattes (DNG semantic masks), read while the starting colour is fitted
        let ((xy, t, camera_look, edited_dng_preview), mattes) = rayon::join(
            || {
                with_dng_lens_ops(&mut raw, dng_lens_ops.as_ref(), fitted.as_ref(), list3, |raw, embedded| {
                    crate::camera_preview::starting_colour_for_photo(raw, &bytes, lens_geometry.as_ref(), embedded, with.infrared && dcp.is_none())
                })
            },
            || dng_mattes(&bytes, &info),
        );
        // (read before `adobe` moves: Camera Raw's profile is borrowed from it)
        let dcp_has_curve = dcp.map(|p| p.color.profile.tone_curve.is_some());
        // a camera with measured looks: the dynamic range the camera developed the shot at (its looks start a stop
        // brighter at DR200)
        let look_model =
            raw.metadata.model.clone().filter(|m| raw.format != lightcraft_raw::RawFormat::Dng && !crate::camera_looks::for_model(m).is_empty());
        let dynamic_range = look_model.as_ref().and_then(|_| lightcraft_meta::fujifilm_dynamic_range(&bytes));
        return Ok(Prepared::Raw(Box::new(PreparedRaw {
            raw,
            look_model,
            dynamic_range,
            for_look,
            has_dcp: dcp.is_some(),
            adobe,
            lens,
            kept_tone,
            scale,
            xy,
            t,
            camera_look,
            mattes,
            edited_dng_preview,
            dcp_has_curve,
            reduced: used_reduced,
        })));
    }
    let d = lightcraft_codecs::decode(&bytes, fit_box(max_edge)).map_err(|e| e.to_string())?;
    drop(bytes);
    let orientation = Orientation::from_exif(d.orientation);
    let (img, alpha) = d.into_working_with_alpha();
    // Decoder fits can bring opaque samples back just below 1.0. Keep a plane only
    // when the source has actual transparency, and fit and orient it with the pixels.
    const OPAQUE: f32 = 1.0 - 1e-4;
    let alpha = alpha.filter(|a| (a.width, a.height) == (img.width, img.height) && a.data.iter().any(|&v| v < OPAQUE)).map(|a| {
        let a = if a.width.max(a.height) > max_edge { fit(&a, max_edge, max_edge, Filter::Mitchell) } else { a };
        Arc::new(a.into_oriented(orientation))
    });
    let img = if img.width.max(img.height) > max_edge { fit(&img, max_edge, max_edge, Filter::Mitchell) } else { img };
    Ok(Prepared::Done(Box::new((img.into_oriented(orientation), None, SourceInfo { alpha, ..SourceInfo::default() }, false))))
}

/// The second half of [`load_bytes_now`]: `prepared` developed at `max_edge` (with the photo's denoised picture beside
/// it when `denoise` names one). Only reads `prepared`: a shared one is developed at several sizes at once, and its
/// mosaic is copied for a whole-sensor demosaic unless this is its only holder.
pub(super) fn develop_prepared(mut prepared: Arc<PreparedRaw>, max_edge: usize, denoise: Option<&DenoiseSpec>) -> Result<Loaded, String> {
    // Previews and thumbnails bin the mosaic straight to (about) the size they need; only
    // larger levels (exports, 1:1) demosaic the whole sensor.
    let t0 = web_time::Instant::now();
    let bin = bin_factor(&prepared.raw, max_edge);
    // (binned: block means, and which colours had a clipped sample in each block)
    let binned = match bin {
        Some(k) => prepared.raw.develop_binned_masked(k, HIGHLIGHT_CLIP).map_err(|e| e.to_string())?,
        None => None,
    };
    let factor = if binned.is_some() { bin.unwrap_or(1) } else { 1 };
    let use_twin_mask = binned.is_some();
    let (img, clip_mask) = match binned {
        Some((img, mask)) => (img, Some(mask)),
        None => {
            let method = if max_edge <= 600 { lightcraft_raw::Method::Bilinear } else { lightcraft_raw::Method::Ahd };
            let wb = prepared.t.wb;
            // demosaiced white balanced (the as-shot white the colour model below applies), camera RGB after it
            // (demosaiced on the sensor's own scale, neutral edges get coloured outlines), and which channels
            // were interpolated from clipped samples (issue #1328). The only holder lends its samples; a shared
            // mosaic is copied, so the others developing it meanwhile keep theirs.
            match Arc::get_mut(&mut prepared) {
                Some(own) => own.raw.take_develop_balanced_masked(method, wb, HIGHLIGHT_CLIP),
                None => prepared.raw.develop_balanced_masked(method, wb, HIGHLIGHT_CLIP),
            }
            .map_err(|e| e.to_string())?
        }
    };
    // a mosaic nobody else holds isn't needed any more (what follows reads only the tags)
    if let Some(own) = Arc::get_mut(&mut prepared) {
        own.raw.data = lightcraft_raw::RawData::U16(Vec::new());
    }
    let PreparedRaw {
        raw,
        adobe,
        has_dcp,
        lens,
        kept_tone,
        scale,
        xy,
        t,
        camera_look,
        mattes,
        edited_dng_preview,
        dcp_has_curve,
        look_model,
        dynamic_range,
        for_look,
        reduced: used_reduced,
    } = &*prepared;
    let (adobe, lens, kept_tone, xy, t, mattes) = (adobe.as_ref(), *lens, *kept_tone, *xy, t, mattes.clone());
    {
        // the same development from the denoised mosaic, when the photo has been denoised
        let twin = denoise.and_then(|spec| denoised_camera_rgb(raw, spec, factor)).filter(|d| d.width == img.width && d.height == img.height);
        // A DNG's own profile look (hue/saturation map, look table), DNG spec chapter 6.
        let tables = lightcraft_raw::profile::ProfileTables::new(&raw.color.profile, lightcraft_raw::color::illuminant_weight(&raw.color, xy));
        // (upstream's measured looks: a raw of a camera with looks, on its own colour; never on Camera Raw's base,
        // whose tables are Adobe's)
        let camera_rgb = look_model
            .clone()
            .filter(|_| tables.is_none() && adobe.is_none())
            .and_then(|model| look_camera_rgb(raw, t, camera_look.as_ref(), model, *dynamic_range, *for_look).map(std::sync::Arc::new));
        let deferred = camera_rgb.as_ref().is_some_and(|c| c.deferred);
        let hue_sat = camera_look.as_ref().and_then(|p| p.hue_sat.as_ref()).filter(|_| !deferred).and_then(crate::camera_preview::HueSat::new);
        let tables = match (adobe.and_then(|a| a.look.as_ref()), tables) {
            (Some(look), Some(t)) => Some(t.with_extra_look(look.table.clone())),
            (_, t) => t,
        };
        let colour = CameraColourModel {
            wb: t.wb,
            matrix: t.matrix,
            gain: 2f32.powf(t.baseline_exposure as f32),
            tables: tables.as_ref(),
            hue_sat: hue_sat.as_ref(),
        };
        // camera RGB → what the pipeline takes: clipped highlights rebuilt, white balance and the colour model applied,
        // fitted to `max_edge` and upright (the same for the plain and the denoised picture)
        // Unbinned denoised twins are already RGB (the product's cell-protected representation). The
        // ordinary demosaic's sensor mask does not describe them; applying it would put Bayer-pattern
        // colour into a uniform protected cell. Binned twins keep the existing block mask.
        let finish = |mut img: Rgb32f, use_mask: bool| {
            let mut stages = vec![("develop", t0.elapsed())];
            stages.push(("transform", t0.elapsed()));
            match (use_mask, &clip_mask) {
                (true, Some(mask)) => colour.rebuild_highlights_masked(&mut img, mask),
                _ => colour.rebuild_highlights(&mut img),
            }
            stages.push(("highlights", t0.elapsed()));
            colour.apply(&mut img);
            stages.push(("colour", t0.elapsed()));
            // a full-size render keeps the picture (fitting it to its own size would copy it, ~390 MB at 33 MP)
            let img = if img.width.max(img.height) > max_edge { fit(&img, max_edge, max_edge, Filter::Box) } else { img };
            stages.push(("fit", t0.elapsed()));
            let img = img.into_oriented(raw.orientation);
            stages.push(("orient", t0.elapsed()));
            (img, stages)
        };
        let (img, stages) = finish(img, true);
        if lightcraft_pipeline::profiling() {
            let mut prev = std::time::Duration::ZERO;
            let parts: Vec<String> = stages
                .iter()
                .map(|(n, t)| {
                    let d = *t - prev;
                    prev = *t;
                    format!("{n} {:.1}", d.as_secs_f64() * 1e3)
                })
                .collect();
            eprintln!("[profile] raw source {}×{} (max {max_edge}, ms after decode): {}", img.width, img.height, parts.join(", "));
        }
        let twin = twin.map(|picture| finish(picture, use_twin_mask).0);
        // White balance re-evaluates the file's own colour model (when it has one and no file-local look sits
        // on top of it, whose matrix an accepted fit has already folded into the camera transform). A model's measured matrices never do: they only give the Kelvin scale its numbers, and the
        // picture is adapted from the as-shot white as every fitted look is (so settings from before that scale
        // existed render exactly as they did, `lightcraft_pipeline::local::legacy_white`).
        let camera_color = (scale.own_matrix && !t.matrix_is_fallback && (camera_look.is_none() || raw.format == lightcraft_raw::RawFormat::Dng))
            .then(|| {
                let tags = lightcraft_raw::ColorData { profile: Default::default(), ..raw.color.clone() };
                Arc::new(lightcraft_pipeline::CameraColor { tags, developed_for: xy, kelvin_tags: scale.kelvin_tags().map(|t| Box::new(t.clone())) })
            });
        let profile_curve = raw.color.profile.tone_curve.as_ref().and_then(dng_tone_curve);
        // an imported profile's own curve is applied per channel, as Adobe applies it (issue #5147); (LightCraft
        // Classic) Camera Raw's base keeps its measured tone chain, the curve on luminance as it was fitted
        let camera_tone_rgb = *has_dcp && adobe.is_none() && profile_curve.is_some();
        let camera_tone = camera_tone_of(*has_dcp, camera_look.as_ref().map(|p| p.tone), profile_curve, kept_tone);
        // Apple ProRAW's own profile curve renders in Lightroom's chain from process V17, whose
        // Contrast adapts to the image as decoded (at its own exposure, before any edit).
        // An eligible DNG with a skipped tone fit has no such curve.
        let proraw = match adobe {
            Some(a) => camera_raw_tone(t.baseline_exposure as f32, &img.data, a.look.as_deref().map(|l| l.curve.as_slice())).map(Arc::new),
            None => (!*has_dcp && camera_look.is_none() && !*edited_dng_preview)
                .then(|| proraw_tone(raw, t.baseline_exposure as f32, &img.data))
                .flatten()
                .map(Arc::new),
        };
        let local_tone = local_tone(raw);
        // From process V18 a curve-less imported profile or an edited DNG that skipped the preview
        // fit uses the default curve, shifted by the camera's measured exposure offset. (LightCraft Classic: not on
        // Camera Raw's base, whose tone is Camera Raw's own)
        let default_tone = (adobe.is_none() && dcp_has_curve.map_or(*edited_dng_preview, |curve| !curve)).then(|| {
            let m = &raw.metadata;
            lightcraft_pipeline::default_tone::camera_ev(m.make.as_deref().unwrap_or(""), m.model.as_deref().unwrap_or(""))
        });
        // LightCraft Classic: on Camera Raw's base path the Calibration primaries go ahead of these tables, as in
        // Camera Raw (`lightcraft_pipeline::calib_pre`)
        let decode_tables = adobe
            .and(tables.clone())
            .map(|t| lightcraft_pipeline::calib_pre::DecodeTables::shared(t, colour.gain));
        let (temp, tint) = scale.as_shot(balanced_white(&raw.color, xy));
        Ok((
            img,
            twin,
            SourceInfo {
                raw: true,
                as_shot_temp: temp,
                as_shot_tint: tint,
                lens,
                relative_wb: scale.relative,
                legacy_relative_wb: scale.legacy_relative,
                camera_color,
                camera_tone,
                camera_rgb,
                camera_tone_rgb,
                default_tone,
                mattes,
                local_tone,
                proraw,
                decode_tables,
                // (the catalog knows the original's size: `media::source_info`)
                native_long: None,
                native_size: None,
                // (the render job's snapshot: `MediaCache::with_profiles`)
                profiles: Default::default(),
                alpha: None,
                // (and the photo's source: `media::source_info`)
                gen_source: None,
            },
            *used_reduced,
        ))
    }
}

/// Which white-balance scale a raw is edited on, decided from the file alone, the way the catalog decides it from
/// the photo's format and camera (`lightcraft_catalog::relative_wb_camera`; a test keeps the two in step).
///
/// A file with colour matrices of its own (DNG) has an absolute scale from its tags. A file without
/// (`camera_preview::file_local_look`) has one when its camera's matrices are measured
/// (`lightcraft_raw::spectral`), else when its camera's white-balance presets give one
/// (`lightcraft_raw::kelvin_presets`): either turns its as-shot multipliers into Kelvin and tint, nothing else — the
/// look stays the file's fit. Any other raw is edited relative to its as-shot look (6500 K / 0 means as shot).
pub(crate) struct WbScaleOf {
    pub(super) own_matrix: bool,
    pub(super) relative: bool,
    /// Kelvin through the camera's measured matrices or presets: edited on the relative scale before those were used.
    pub(super) legacy_relative: bool,
    /// The as-shot white through the measured matrices or the presets, when that is where the scale comes from.
    pub(super) scale_white: Option<lightcraft_color::Xy>,
    /// The camera's measured matrices, when they give the scale.
    camera: Option<&'static lightcraft_raw::spectral::Camera>,
    /// (LightCraft Classic) A DNG's colour tags with the matrices of Camera Raw's Adobe Standard profile of its camera,
    /// when the scale reads through them rather than the file's own ([`dng_adobe_standard`]).
    kelvin_tags: Option<Box<lightcraft_raw::ColorData>>,
}

/// (LightCraft Classic) Where Camera Raw keeps its Adobe Standard camera profiles (`LIGHTCRAFT_ADOBE_PROFILES`
/// names another folder; empty turns this off).
fn adobe_standard_dirs() -> Vec<std::path::PathBuf> {
    if let Some(d) = std::env::var_os("LIGHTCRAFT_ADOBE_PROFILES") {
        return if d.is_empty() { Vec::new() } else { vec![d.into()] };
    }
    if crate::host_data_off() || !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let rel = "Library/Application Support/Adobe/CameraRaw/CameraProfiles/Adobe Standard";
    let mut v = vec![std::path::Path::new("/").join(rel)];
    if let Some(home) = std::env::var_os("HOME") {
        v.push(std::path::Path::new(&home).join(rel));
    }
    v
}

/// (LightCraft Classic) The file names an Adobe Standard profile of this camera may have, lower case.
fn adobe_standard_names(make: Option<&str>, model: &str) -> Vec<String> {
    let model = model.trim();
    let brand = make.and_then(|m| m.split_whitespace().next()).unwrap_or("");
    let mut models = vec![model.to_string()];
    // Canon writes "EOS R5m2" where Adobe names the "EOS R5 Mark II"
    for (n, roman) in [("m2", "II"), ("m3", "III"), ("m4", "IV"), ("m5", "V")] {
        if let Some(head) = model.strip_suffix(n).filter(|h| h.ends_with(|c: char| c.is_ascii_digit())) {
            models.push(format!("{head} Mark {roman}"));
        }
    }
    // (Camera Raw takes a camera's "Adobe Standard v2" where there is one: the EOS R's, Dec 2026)
    let mut out = Vec::new();
    for suffix in ["adobe standard v2.dcp", "adobe standard.dcp"] {
        for m in &models {
            if !brand.is_empty() && !m.to_ascii_lowercase().starts_with(&brand.to_ascii_lowercase()) {
                out.push(format!("{brand} {m} {suffix}").to_ascii_lowercase());
            }
            out.push(format!("{m} {suffix}").to_ascii_lowercase());
        }
    }
    out
}

/// (LightCraft Classic) An Adobe Standard profile named for a product with the camera model in brackets ("DJI AIR 2S
/// (FC3411) Adobe Standard.dcp" for a DNG whose model is FC3411), v2 first.
fn bracketed_profile<'a>(listing: &'a std::collections::HashMap<String, std::path::PathBuf>, make: Option<&str>, model: &str) -> Option<&'a std::path::PathBuf> {
    let model = model.trim().to_ascii_lowercase();
    let brand = make.and_then(|m| m.split_whitespace().next()).unwrap_or("").to_ascii_lowercase();
    if model.is_empty() {
        return None;
    }
    let tags = [format!("({model})"), format!("({brand} {model})")];
    [" adobe standard v2.dcp", " adobe standard.dcp"].iter().find_map(|suffix| {
        listing
            .iter()
            .filter(|(name, _)| name.ends_with(suffix) && (brand.is_empty() || name.starts_with(&brand)) && tags.iter().any(|t| name.contains(t.as_str())))
            .min_by(|a, b| a.0.cmp(b.0))
            .map(|(_, path)| path)
    })
}

/// (LightCraft Classic) Camera Raw's installed Adobe Standard profile of a camera, read once per model.
pub(crate) fn adobe_standard_profile(make: Option<&str>, model: &str) -> Option<Arc<lightcraft_raw::dcp::DcpProfile>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Found = Option<Arc<lightcraft_raw::dcp::DcpProfile>>;
    static LISTING: OnceLock<HashMap<String, std::path::PathBuf>> = OnceLock::new();
    static CACHE: OnceLock<Mutex<HashMap<String, Found>>> = OnceLock::new();
    let listing = LISTING.get_or_init(|| {
        let mut map = HashMap::new();
        for dir in adobe_standard_dirs() {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if let Some(name) = e.file_name().to_str() {
                    map.entry(name.to_ascii_lowercase()).or_insert_with(|| e.path());
                }
            }
        }
        map
    });
    if listing.is_empty() {
        return None;
    }
    let key = format!("{}|{model}", make.unwrap_or(""));
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    cache
        .entry(key)
        .or_insert_with(|| {
            let path = adobe_standard_names(make, model).into_iter().find_map(|n| listing.get(&n)).or_else(|| bracketed_profile(listing, make, model))?;
            let profile = lightcraft_raw::dcp::parse_dcp(&std::fs::read(path).ok()?).ok()?;
            lightcraft_raw::color::has_matrix(&profile.color).then(|| Arc::new(profile))
        })
        .clone()
}

/// (LightCraft Classic) The as-shot white of a raw through the matrices of Camera Raw's installed Adobe Standard
/// profile of its camera: only the white-balance scale is taken from it, never the colour.
/// What [`camera_raw_base`] found for a raw: Adobe Standard for its camera, the exposure Adobe gives it over the
/// file's own white level (EV), and the Adobe Color look when it is installed.
struct CameraRawBase {
    profile: Arc<lightcraft_raw::dcp::DcpProfile>,
    exposure: f64,
    look: Option<Arc<crate::adobe_table::Look>>,
}

/// What Camera Raw adds to a raw's own exposure (EV over the file's white level and the file's own baseline exposure)
/// for one camera: one value per ISO from the listed ISO up (the first also below it), and for a camera whose
/// downsized raws are stored as linear RGB, the value for those.
struct AdobeExposure {
    by_iso: &'static [(u32, f64)],
    linear: Option<f64>,
    /// Only for a raw that records its own exposure bias (a stand-in value for a Fujifilm body that was not measured:
    /// it holds for the bodies whose raws record the bias, and the others shift by their dynamic-range setting).
    needs_bias: bool,
    /// For a CR2 raw: the white level Adobe DNG Converter measures the file's own white against (its `BaselineExposure`
    /// is the camera's value plus log2 of the file's white over it, above black).
    cr2_white: Option<f64>,
}

/// Fujifilm bodies of the generations whose raws record `RawExposureBias` and that Camera Raw reads the
/// [`camera_raw_exposure_of`] way (X-Trans IV and V, and the GFX).
fn fujifilm_bias_body(model: &str) -> bool {
    const BODIES: [&str; 17] = [
        "X100V", "X100VI", "X-T3", "X-T4", "X-T5", "X-T50", "X-T30", "X-T30 II", "X-T30 III", "X-S10", "X-S20", "X-H2", "X-H2S", "X-E4",
        "X-E5", "X-M5", "X-Pro3",
    ];
    BODIES.contains(&model) || model.starts_with("GFX")
}

/// (LightCraft Classic) Camera Raw's exposure for `model` ([`AdobeExposure`]), measured on our rig (Dec 12–13 2026)
/// from Adobe DNG Converter's output, `BaselineExposure` plus log2 of the file's white range over the DNG's:
/// - Canon: one raw per ISO, Canon's white level against the 14-bit top Adobe scales to;
/// - Fujifilm: Adobe's `BaselineExposure` is the camera's own value less 0.5 and less the RAF's `RawExposureBias`, at
///   every ISO and dynamic-range setting (39 X100VI and 22 X-T30 II conversions, exact to 0.01); the decoder already
///   turns that bias into the file's baseline exposure, so only the camera's value less 0.5 is here, and a Fujifilm
///   body that was not measured takes the X-T3 / X-T4 one;
/// - Sony: 0.35 at every ISO (ILCE-7M4 downsized linear raws from ISO 800 to 32000, ILCE-7 from 125 to 6400), plus
///   the white term: the ILCE-7's white is 16300 over a black of 512 in the DNG, 16383 here; the linear raws' is
///   16383 over 1024 in the DNG, 16895 over 1024 here. Renders of 18 linear raws through this path land on Camera
///   Raw's within ±0.06 EV at the centre of the frame. The ILCE-7M4's full-size raws (none at hand) are taken at 0.35.
///
/// `None` for a camera that was not measured.
fn camera_raw_exposure_of(make: Option<&str>, model: &str) -> Option<AdobeExposure> {
    let brand = make.map(|m| m.trim().to_ascii_uppercase()).unwrap_or_default();
    let rows = match model.trim() {
        // (ISO 250 and 320 of the Mark II were not in the samples: taken to step where the R5 C's do)
        "Canon EOS R5m2" | "Canon EOS R5 Mark II" => AdobeExposure::per_iso(&[(100, 0.196), (125, 0.377), (320, 0.191)]),
        "Canon EOS R5 C" => AdobeExposure::per_iso(&[(100, 0.436), (125, 0.517), (320, 0.431), (1250, 0.281)]),
        "ILCE-7M4" if brand.starts_with("SONY") => AdobeExposure { linear: Some(0.397), ..AdobeExposure::per_iso(&[(0, 0.35)]) },
        "ILCE-7" if brand.starts_with("SONY") => AdobeExposure::per_iso(&[(0, 0.358)]),
        "X100VI" if brand.starts_with("FUJIFILM") => AdobeExposure::per_iso(&[(0, -0.70)]),
        "X-T30 II" if brand.starts_with("FUJIFILM") => AdobeExposure::per_iso(&[(0, -0.60)]),
        "X-T4" | "X-T3" if brand.starts_with("FUJIFILM") => AdobeExposure::per_iso(&[(0, -0.65)]),
        m if brand.starts_with("FUJIFILM") && fujifilm_bias_body(m) => AdobeExposure { needs_bias: true, ..AdobeExposure::per_iso(&[(0, -0.65)]) },
        // (ten CR2s from ISO 100 to 2500, Dec 14 2026: whites 10749 / 11892 / 14338 over blacks 512 / 2048 gave -0.18 to
        // +0.32, every one log2 of its white over 11892, to 0.01)
        "Canon EOS 80D" if brand.starts_with("CANON") => AdobeExposure { cr2_white: Some(11892.0), ..AdobeExposure::per_iso(&[(0, 0.0)]) },
        _ => return None,
    };
    Some(rows)
}

impl AdobeExposure {
    const fn per_iso(by_iso: &'static [(u32, f64)]) -> Self {
        AdobeExposure { by_iso, linear: None, needs_bias: false, cr2_white: None }
    }
}

/// Camera Raw's exposure for a raw of `model` at `iso` ([`camera_raw_exposure_of`]); `linear`: the raw is stored as
/// linear RGB, not a mosaic. `None` for a camera or variant that was not measured, or a camera measured per ISO
/// when the ISO is unknown.
fn camera_raw_exposure(make: Option<&str>, model: &str, iso: Option<u32>, linear: bool) -> Option<f64> {
    let e = camera_raw_exposure_of(make, model)?;
    if linear {
        return e.linear;
    }
    let iso = match (iso, e.by_iso) {
        (Some(iso), _) => iso,
        (None, [(_, v)]) => return Some(*v),
        (None, _) => return None,
    };
    // the nearest measured ISO at or below (the first one for anything lower)
    Some(e.by_iso.iter().rev().find(|(at, _)| *at <= iso).or(e.by_iso.first())?.1)
}

/// (LightCraft Classic) `LIGHTCRAFT_ADOBE_BASE=0` turns Camera Raw's base off (read once).
fn adobe_base_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LIGHTCRAFT_ADOBE_BASE").is_some_and(|v| v == "0"))
}

/// EV added to every covered raw's exposure for measuring against Camera Raw (`LIGHTCRAFT_ADOBE_EXPOSURE_TRIAL`, read
/// once; 0 without it).
fn exposure_trial() -> f64 {
    static TRIAL: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *TRIAL.get_or_init(|| {
        std::env::var("LIGHTCRAFT_ADOBE_EXPOSURE_TRIAL").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0)
    })
}

/// Which sources of Camera Raw's exposure are used (`LIGHTCRAFT_ADOBE_SOURCES`, a comma list of `adobe`, `measured`
/// and `estimated`, for measuring one against another; all without it). Read once.
fn exposure_source_on(source: &str) -> bool {
    static ON: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("LIGHTCRAFT_ADOBE_SOURCES").ok()).as_deref().is_none_or(|list| list.split(',').any(|s| s.trim() == source))
}

/// (LightCraft Classic) Camera Raw's exposure for a decoded raw over its own white level and baseline exposure, from
/// the first source that has its camera:
/// 1. Adobe's own values, read from the owner's Adobe DNG Converter ([`crate::adobe_cameras`]);
/// 2. the values we measured on our rig ([`camera_raw_exposure_of`]);
/// 3. an estimate from the camera's own JPEGs, once enough frames were measured ([`crate::exposure_estimate`]).
///
/// `LIGHTCRAFT_ADOBE_TRACE=1` prints which one each raw takes.
fn camera_raw_exposure_for(raw: &lightcraft_raw::RawImage, forced: Option<f64>) -> Option<(f64, &'static str)> {
    if let Some(ev) = forced {
        return Some((ev, "forced"));
    }
    let model = raw.metadata.model.as_deref()?;
    let make = raw.metadata.make.as_deref();
    let linear = raw.cpp == 3;
    let measured = || {
        let row = camera_raw_exposure_of(make, model)?;
        if row.needs_bias && raw.color.baseline_exposure == 0.0 {
            return None;
        }
        if raw.format == lightcraft_raw::RawFormat::Cr2 {
            let (black, white) = (f64::from(raw.black.mean()), f64::from(raw.white_at(0)));
            return row.cr2_white.and_then(|n| canon_cr2(camera_raw_exposure(make, model, raw.metadata.iso, false)?, n, black, white, raw.color.baseline_exposure));
        }
        camera_raw_exposure(make, model, raw.metadata.iso, linear)
    };
    let (ev, source) = if let Some(ev) = exposure_source_on("adobe").then(|| crate::adobe_cameras::exposure(raw)).flatten() {
        (ev, "Adobe DNG Converter")
    } else if let Some(ev) = exposure_source_on("measured").then(measured).flatten() {
        (ev, "measured")
    } else {
        let ev = exposure_source_on("estimated").then(|| crate::exposure_estimate::estimate(make, model, linear)).flatten()?;
        (ev, ESTIMATED)
    };
    if std::env::var_os("LIGHTCRAFT_ADOBE_TRACE").is_some_and(|v| v == "1") {
        let (black, white) = (raw.black.mean(), raw.white_at(0));
        let iso = raw.metadata.iso.unwrap_or(0);
        eprintln!(
            "[camera-raw] {} {model} ISO {iso} black {black} white {white} file {:+.3}: {ev:+.4} EV ({source})",
            make.unwrap_or("?"),
            raw.color.baseline_exposure
        );
    }
    Some((ev, source))
}

/// Camera Raw's exposure for a Canon CR2: Adobe DNG Converter keeps the file's own black and white level in the DNG and
/// adds log2 of that white over `nominal` (above black) to the camera's value `v`, rounded to 0.01 (ten EOS 80D CR2s
/// from ISO 100 to 2500, Dec 14 2026). The decoder may report a raised white (16383 for an 80D file stating 14338) with
/// the difference as the file's baseline exposure `file_ev`, so the stated white is recovered from the two. `None` for
/// levels that make no sense.
fn canon_cr2(v: f64, nominal: f64, black: f64, white: f64, file_ev: f64) -> Option<f64> {
    let stated = black + (white - black) / 2f64.powf(file_ev);
    (stated > black && nominal > black && stated.is_finite()).then(|| ((v + ((stated - black) / (nominal - black)).log2()) * 100.0).round() / 100.0)
}

/// [`camera_raw_exposure_for`]'s source for an exposure estimated from the camera's JPEGs.
const ESTIMATED: &str = "estimated from its JPEGs";

/// Whether a raw of this camera (`make`, `model`; a format without colour tags of its own) is developed as Camera
/// Raw develops it ([`camera_raw_base`]): a source has its exposure ([`camera_raw_exposure_for`]) and its Adobe
/// Standard profile is installed.
pub(crate) fn camera_raw_base_covers(make: Option<&str>, model: &str) -> bool {
    let known = (exposure_source_on("adobe") && crate::adobe_cameras::covers(make, model))
        || (exposure_source_on("measured") && camera_raw_exposure_of(make, model).is_some())
        || (exposure_source_on("estimated") && crate::exposure_estimate::covers(make, model));
    !adobe_base_off() && known && adobe_standard_profile(make, model).is_some()
}

/// A catalog photo's Exif make (`None` when empty) and model: [`lightcraft_catalog::Meta::camera`] less the make.
/// With no make recorded (catalogs from before it was), the make is taken from the camera's name where it divides into
/// a make and model on Camera Raw's base, as [`kelvin_camera`] does, so the per-camera keys and lookups still find it.
fn make_model(p: &lightcraft_catalog::Photo) -> (Option<&str>, &str) {
    let (camera, make) = (p.meta.camera.trim(), p.meta.make.trim());
    if make.is_empty() {
        return match camera_raw_split(camera) {
            Some(at) => (Some(camera[..at].trim_end()), camera[at..].trim()),
            None => (None, camera),
        };
    }
    let model = camera.strip_prefix(make).unwrap_or(camera).trim();
    (Some(make), model)
}

/// Where the joined make and model `camera` divides into a make and a model that `covers` takes: the byte offset the
/// model starts at, trying the shortest make first. The make can be several words ("NIKON CORPORATION"), and Canon's
/// model names its maker ("Canon Canon EOS R5m2").
fn split_camera(camera: &str, covers: impl Fn(Option<&str>, &str) -> bool) -> Option<usize> {
    let starts = camera.char_indices().zip(camera.chars().skip(1)).filter(|((_, c), next)| c.is_whitespace() && !next.is_whitespace());
    starts.map(|((i, c), _)| i + c.len_utf8()).find(|&at| covers(Some(camera[..at].trim()), camera[at..].trim()))
}

/// [`camera_raw_base_covers`] for a catalog photo: a raw developed from a fitted look whose camera is covered.
pub(crate) fn camera_raw_base_covers_photo(p: &lightcraft_catalog::Photo) -> bool {
    if !p.fitted_look() {
        return false;
    }
    let (make, model) = make_model(p);
    camera_raw_base_covers(make, model)
}

/// (LightCraft Classic) What the Camera Raw data in use says about a photo's camera (0: nothing): the Adobe table's
/// entry and the JPEG estimate of its camera, for its decode and render keys (`media::quick::decoder_key`). A table
/// or an estimate that comes, goes or changes re-renders that camera's photos alone; every other photo (other
/// cameras, JPEGs, HEICs) keeps its keys.
pub(crate) fn camera_raw_key(p: &lightcraft_catalog::Photo) -> u64 {
    if !p.fitted_look() || adobe_base_off() {
        return 0;
    }
    let (make, model) = make_model(p);
    let adobe = if exposure_source_on("adobe") { crate::adobe_cameras::camera_key(make, model) } else { 0 };
    let estimate = if exposure_source_on("estimated") { crate::exposure_estimate::camera_key(make, model) } else { 0 };
    if adobe == 0 && estimate == 0 {
        return 0;
    }
    lightcraft_preview::Hasher128::new().str("camera-raw-data").u64(adobe).u64(estimate).finish().0 as u64 | 1
}

/// (LightCraft Classic) Whether a raw of `camera` ([`lightcraft_catalog::Meta::camera`]: make and model joined) edits
/// white balance in Kelvin because it develops on Camera Raw's base ([`camera_raw_base_covers`]), as [`WbScaleOf`]
/// decides from the file: the catalog asks through [`lightcraft_catalog::set_kelvin_cameras`] ([`install_kelvin_cameras`]).
fn kelvin_camera(camera: &str) -> bool {
    camera_raw_split(camera.trim()).is_some()
}

/// [`split_camera`] by [`camera_raw_base_covers`]: where `camera` divides into a make and model developed on Camera
/// Raw's base (`None`: it does nowhere).
fn camera_raw_split(camera: &str) -> Option<usize> {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};
    // (asked for many photos at a time: kept per camera while the Camera Raw data stays the same)
    static SEEN: Mutex<Option<(u64, HashMap<String, Option<usize>>)>> = Mutex::new(None);
    if adobe_base_off() {
        return None;
    }
    let generation = crate::adobe_cameras::cache_key() ^ crate::exposure_estimate::cache_key().rotate_left(17);
    if let Some((g, map)) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *g == generation
        && let Some(&v) = map.get(camera)
    {
        return v;
    }
    let split = split_camera(camera, camera_raw_base_covers);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = seen.as_ref().is_none_or(|(g, _)| *g != generation);
    if fresh {
        *seen = Some((generation, HashMap::new()));
    }
    if let Some((_, map)) = seen.as_mut() {
        map.insert(camera.to_string(), split);
    }
    split
}

/// (LightCraft Classic) Have the catalog's [`lightcraft_catalog::relative_wb_camera`] take the cameras developed on
/// Camera Raw's base as Kelvin cameras ([`kelvin_camera`]). Called when a session is made.
pub(crate) fn install_kelvin_cameras() {
    lightcraft_catalog::set_kelvin_cameras(kelvin_camera);
}

/// (LightCraft Classic) A Sony body's reference for the colour calibration Camera Raw gives each camera unit: red and
/// blue over green of the 6000 K white-balance preset of the unit Adobe's matrices stand for. Camera Raw calibrates a
/// unit by this over the unit's own preset (`CameraCalibration` in Adobe DNG Converter's output: 0.9425 / 0.9927 and
/// 0.9349 / 0.9964 on the two lens setups of one ILCE-7M4, whose presets differ by lens; 1.027 / 0.9406 on an ILCE-7),
/// measured from 22 conversions (Dec 2026), exact to 0.0005.
fn sony_calibration_reference(model: &str) -> Option<[f64; 2]> {
    match model {
        "ILCE-7M4" => Some([2.508_06, 1.461_72]),
        "ILCE-7" => Some([2.559_50, 1.319_10]),
        _ => None,
    }
}

/// The red and blue `CameraCalibration` for a unit whose 6000 K preset is `preset` (R, G, B), against the body's
/// reference; `None` outside the range Camera Raw uses (0.8 to 1.25).
fn sony_calibration([ref_r, ref_b]: [f64; 2], preset: [f64; 3]) -> Option<[f64; 2]> {
    let cal = [ref_r * preset[1] / preset[0], ref_b * preset[1] / preset[2]];
    cal.iter().all(|c| (0.8..=1.25).contains(c)).then_some(cal)
}

/// (LightCraft Classic) Which of a Canon or Fujifilm unit's own white-balance presets Camera Raw calibrates it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnitPreset {
    /// Canon's Daylight preset (5200 K, `WB_RGGBLevelsDaylight`).
    Daylight,
    /// Fujifilm's D65 entry of `WB_GRBLevelsStandard` (tag 0xf00c).
    D65,
    /// Canon's Fluorescent preset (`WB_RGGBLevelsFluorescent`, read from the raw by [`canon_fluorescent`]: the raw
    /// decoder leaves it out of the Kelvin presets).
    Fluorescent,
}

/// (LightCraft Classic) A Canon or Fujifilm body's reference for the colour calibration Camera Raw gives each camera
/// unit, as [`sony_calibration_reference`] is a Sony body's: red and blue over green of a preset ([`UnitPreset`]) of the
/// unit Adobe's matrices stand for. Camera Raw calibrates a unit by this over the unit's own preset (`CameraCalibration`
/// with signature `com.adobe`, which Adobe Standard's matrices take). Measured Dec 2026 from Adobe DNG Converter's
/// output of 39 raws: where there were two units (EOS R5 Mark II, EOS R5 C, X-T30 II) they agree to 0.0005, the
/// EOS R5 and R5 C share one, and the X-T4's equals the X-T30 II's. (The EOS R50 V fits no preset this way: none.)
///
/// The EOS R7's red follows its Fluorescent preset instead, and its blue its Daylight one. DNG Converter's output of two
/// R7 units (serials 023032001483 and 012031000212, whose presets differ) gives red references 1.7813 and 1.7783 by
/// Daylight but 1.5070 and 1.5070 by Fluorescent, and blue 1.5059 and 1.5058 by Daylight. With the Daylight average
/// the first unit read 4900 K As Shot where Lightroom Classic reads 4950 K.
fn unit_calibration_reference(model: &str) -> Option<([UnitPreset; 2], [f64; 2])> {
    let model = model.trim();
    let model = model.strip_prefix("Canon ").unwrap_or(model);
    if model == "EOS R7" {
        return Some(([UnitPreset::Fluorescent, UnitPreset::Daylight], [1.507_0, 1.505_9]));
    }
    let (which, reference) = match model {
        "EOS R5m2" => (UnitPreset::Daylight, [1.875_0, 1.540_1]),
        "EOS R5 C" => (UnitPreset::Daylight, [1.924_9, 1.868_1]),
        "EOS R5" => (UnitPreset::Daylight, [1.924_8, 1.868_2]),
        "EOS R" => (UnitPreset::Daylight, [1.984_3, 1.462_8]),
        "EOS R6" => (UnitPreset::Daylight, [1.865_3, 1.570_3]),
        "EOS R6m2" => (UnitPreset::Daylight, [1.892_7, 1.499_0]),
        "EOS 80D" => (UnitPreset::Daylight, [1.768_5, 1.665_0]),
        "X-T30 II" => (UnitPreset::D65, [2.076_2, 1.572_9]),
        "X-T4" => (UnitPreset::D65, [2.076_1, 1.572_9]),
        "X100VI" => (UnitPreset::D65, [2.036_4, 1.652_3]),
        _ => return None,
    };
    Some(([which; 2], reference))
}

/// The EOS R7's red reference by its Daylight preset (the two measured units' average), used when its Fluorescent
/// preset can't be read.
const R7_DAYLIGHT_RED: f64 = 1.779_8;

/// (LightCraft Classic) A Canon raw's Fluorescent preset (R, G, B with green = 1), from its `ColorData` record list:
/// 5-word records `R G G B Kelvin` in the order Daylight (5200 K), Shade (7000), Cloudy (6000), Tungsten (3200),
/// Fluorescent, little-endian. Found by that run of stated temperatures; `None` without exactly one such run.
fn canon_fluorescent(bytes: &[u8]) -> Option<[f64; 3]> {
    let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let mut found = None;
    for i in 0..bytes.len().saturating_sub(50) {
        // (a cheap first test on Daylight's 5200 K before the rest)
        if bytes[i + 8] != 0x50 || bytes[i + 9] != 0x14 {
            continue;
        }
        if word(i + 18) != 7000 || word(i + 28) != 6000 || word(i + 38) != 3200 {
            continue;
        }
        let [r, g1, g2, b, k] = [40, 42, 44, 46, 48].map(|o| word(i + o));
        if !(2500..=5000).contains(&k) || r == 0 || b == 0 || g1 == 0 || g2 == 0 || found.is_some() {
            return None;
        }
        let g = (f64::from(g1) + f64::from(g2)) / 2.0;
        found = Some([f64::from(r) / g, 1.0, f64::from(b) / g]);
    }
    found
}

/// (LightCraft Classic) The `CameraCalibration` Camera Raw gives a Canon or Fujifilm unit ([`unit_calibration_reference`])
/// from the presets its raw carries; `None` for another camera, a raw without the preset, or a calibration outside the
/// range Camera Raw uses (0.8 to 1.25).
fn unit_calibration(
    model: &str,
    presets: Option<&lightcraft_raw::kelvin_presets::KelvinPresets>,
    fluorescent: impl FnOnce() -> Option<[f64; 3]>,
) -> Option<lightcraft_color::Mat3> {
    let (which, reference) = unit_calibration_reference(model)?;
    let presets = presets?;
    let mut fluorescent = Some(fluorescent);
    let mut fluorescent_preset = None;
    let mut preset = |which: UnitPreset| -> Option<[f64; 3]> {
        Some(match which {
            UnitPreset::Daylight => presets.points().iter().find(|(k, _)| (k - 5200.0).abs() < 1.0).map(|(_, m)| m.map(f64::from))?,
            UnitPreset::D65 => presets.neutral_pair()?[1].map(f64::from),
            UnitPreset::Fluorescent => {
                if let Some(read) = fluorescent.take() {
                    fluorescent_preset = read();
                }
                fluorescent_preset?
            }
        })
    };
    // (each channel against its own preset, in the range Camera Raw uses: 0.8 to 1.25)
    let channel = |reference: f64, level: f64, green: f64| Some(reference * green / level).filter(|c| (0.8..=1.25).contains(c));
    let red = match preset(which[0]) {
        Some(p) => channel(reference[0], p[0], p[1])?,
        // (no Fluorescent preset to hand: the R7's red by Daylight, the two units' average, one As Shot step out at most)
        None if which[0] == UnitPreset::Fluorescent => preset(UnitPreset::Daylight).and_then(|p| channel(R7_DAYLIGHT_RED, p[0], p[1]))?,
        None => return None,
    };
    let blue = preset(which[1]).and_then(|p| channel(reference[1], p[2], p[1]))?;
    Some(lightcraft_color::Mat3::diag(red, 1.0, blue))
}

/// (LightCraft Classic) The colour tags a covered raw ([`camera_raw_base_covers`]) gets as Camera Raw reads it: a Canon
/// or Fujifilm unit's colour calibration ([`unit_calibration`]), and for a Sony one:
/// - its unit's colour calibration ([`sony_calibration_reference`]; Camera Raw uses one from 0.8 to 1.25 only);
/// - a raw stored as linear RGB comes already balanced with unit multipliers, and its own tags say how
///   ([`lightcraft_raw::sony_white`]: `AnalogBalance` and `AsShotNeutral`, as Adobe DNG Converter writes them). Without
///   them it read 2336 K / -176 and rendered at the camera's auto white balance.
pub(crate) fn camera_raw_white(
    format: lightcraft_raw::RawFormat,
    cpp: usize,
    model: &str,
    color: &mut lightcraft_raw::ColorData,
    wb_multipliers: Option<[f32; 3]>,
    bytes: &[u8],
) {
    use lightcraft_raw::RawFormat;
    // (a Canon or Fujifilm unit's calibration from its own presets, as for a Sony one)
    if matches!(format, RawFormat::Cr3 | RawFormat::Cr2 | RawFormat::Raf) {
        if let Some(m) = unit_calibration(model, color.kelvin_presets.as_ref(), || canon_fluorescent(bytes)) {
            color.camera_calibration = [Some(m), Some(m)];
        }
        return;
    }
    if format != RawFormat::Arw {
        return;
    }
    if let Some(ref_rb) = sony_calibration_reference(model.trim())
        && let Some([r, b]) = lightcraft_raw::sony_white::sony_preset_6000k(bytes).and_then(|p| sony_calibration(ref_rb, p))
    {
        let m = lightcraft_color::Mat3::diag(r, 1.0, b);
        color.camera_calibration = [Some(m), Some(m)];
    }
    let unit = wb_multipliers.is_some_and(|m| m == [1.0; 3]);
    if cpp != 3 || !unit || color.as_shot_neutral.is_some() || color.as_shot_white_xy.is_some() {
        return;
    }
    if let Some(w) = lightcraft_raw::sony_white::sony_linear_white(bytes) {
        color.analog_balance = Some(w.analog_balance);
        color.as_shot_neutral = Some(w.as_shot_neutral);
    }
}

/// How much of the lens data's vignetting correction (in stops) Camera Raw's lens profile applies: measured on
/// four Canon RF 28-70mm F2 frames (f/2 to f/4.5) against Camera Raw 18 with and without its profile, 0.73 to 0.83.
const CAMERA_RAW_VIGNETTE: f64 = 0.78;

/// `v` refitted to its gain raised to [`CAMERA_RAW_VIGNETTE`], over the frame (`aspect`: short edge / long edge).
pub(crate) fn camera_raw_vignette(v: &mut lightcraft_develop::EmbeddedVignette, aspect: f64) {
    vignette_to_power(v, aspect, CAMERA_RAW_VIGNETTE);
}

/// `v` refitted to its gain raised to `power` (its correction in stops scaled by `power`), over the frame (`aspect`:
/// short edge / long edge). A refit that strays from its target leaves `v` as it was.
pub(crate) fn vignette_to_power(v: &mut lightcraft_develop::EmbeddedVignette, aspect: f64, power: f64) {
    if v.radius.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || v.k.coefficients().iter().all(|k| *k == 0.0) || !power.is_finite() || power == 1.0 {
        return;
    }
    let corner = 0.5 * (1.0 + aspect * aspect).sqrt() / v.radius;
    let own = *v;
    if let Some(k) = fit_radial_gain(corner, |r2| Some(own.gain_at_radius_squared(r2)).filter(|g| *g > 0.0).map(|g| g.powf(power))) {
        v.k = k.into();
    }
}

/// A DNG `FixVignetteRadial` gain at squared radius `r2`: 1 + Σ kᵢ r^(2i+2).
fn radial_gain(k: &[f64; 5], r2: f64) -> f64 {
    1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4]))))
}

/// The `FixVignetteRadial` coefficients whose gain follows `target` (gain at a squared radius, `None`: unusable) out to
/// `corner` (the frame's corner in the vignette's radius units), least squares on 48 radii; `None` when the target
/// fails anywhere or the fit strays more than 0.02 from it.
fn fit_radial_gain(corner: f64, target: impl Fn(f64) -> Option<f64>) -> Option<[f64; 5]> {
    let radii = || (1..=48).map(|i| (corner * f64::from(i) / 48.0).powi(2));
    let (mut a, mut b) = ([[0.0f64; 5]; 5], [0.0f64; 5]);
    for r2 in radii() {
        let y = target(r2).filter(|g| g.is_finite())? - 1.0;
        let basis: [f64; 5] = std::array::from_fn(|j| r2.powi(j as i32 + 1));
        for j in 0..5 {
            b[j] += basis[j] * y;
            for l in 0..5 {
                a[j][l] += basis[j] * basis[l];
            }
        }
    }
    // Gaussian elimination with partial pivoting
    for c in 0..5 {
        let p = (c..5).max_by(|x, y| a[*x][c].abs().total_cmp(&a[*y][c].abs())).unwrap_or(c);
        a.swap(c, p);
        b.swap(c, p);
        if a[c][c].abs() < 1e-30 {
            return None;
        }
        for r in c + 1..5 {
            let f = a[r][c] / a[c][c];
            for l in c..5 {
                a[r][l] -= f * a[c][l];
            }
            b[r] -= f * b[c];
        }
    }
    let mut k = [0.0f64; 5];
    for c in (0..5).rev() {
        let s: f64 = (c + 1..5).map(|l| a[c][l] * k[l]).sum();
        k[c] = (b[c] - s) / a[c][c];
    }
    let worst = radii().map(|r2| target(r2).map_or(f64::INFINITY, |g| (radial_gain(&k, r2) - g).abs())).fold(0.0, f64::max);
    (k.iter().all(|x| x.is_finite()) && worst < 0.02).then_some(k)
}

/// (LightCraft Classic) Bodies whose own shading table ([`sony_shading`]) was checked against Camera Raw's lens profiles.
const SONY_SHADING_MEASURED: [&str; 1] = ["ILCE-7M4"];

/// One stop of brightening in Sony's shading table.
const SONY_SHADING_PER_EV: f64 = 8707.0;

/// How much of its shading table Camera Raw still corrects on a Sony raw stored as linear RGB ("M" and "S" sizes): the
/// camera has corrected most of it in the file already.
const SONY_LINEAR_SHADING_SHARE: f64 = 0.36;

/// (LightCraft Classic) The vignetting correction Camera Raw gives a Sony raw stored as linear RGB, from the shading
/// table the raw records (`VignettingCorrParams`, 16 samples from the centre to the corner of the frame, evenly spaced in
/// radius), for a body it was checked on whose raws are developed as Camera Raw develops them
/// ([`camera_raw_base_covers`]). Measured on 18 ILCE-7M4 "M" raws (FE 50mm F1.8, Tamron 28-75mm F2.8 A036, f/2.8 to
/// f/14, ISO 800 to 32000) against Camera Raw with and without its lens profile (Dec 2026):
/// - the table is the whole correction in stops times [`SONY_SHADING_PER_EV`] (within 0.07 stops rms of Adobe's lens
///   profile at each shot's focal length and aperture), but the camera already applied most of it to these raws: Camera
///   Raw brightens the corners by only 0.06 to 0.45 stops, [`SONY_LINEAR_SHADING_SHARE`] of the table within 0.04
///   stops rms (0.19 at worst) over the outer rings;
/// - the lens database's profile, applied as for other raws, brightened the corners by up to 1.5 stops too much (the
///   Tamron's data is for f/2.8 only, and these raws need far less than a full correction anyway).
///
/// `None` for anything else (the full-size mosaic raws were not available to check), a table that is not a correction
/// (falling, or more than 3 stops), or a frame other than the full 3:2 one the table describes.
pub(crate) fn sony_shading(raw: &lightcraft_raw::RawInfo) -> Option<lightcraft_develop::EmbeddedVignette> {
    if raw.format != lightcraft_raw::RawFormat::Arw {
        return None;
    }
    let model = raw.metadata.model.as_deref()?.trim();
    if !SONY_SHADING_MEASURED.contains(&model) || !camera_raw_base_covers(raw.metadata.make.as_deref(), model) {
        return None;
    }
    let sony = raw.lens_metadata.sony.as_ref()?;
    if !sony.geometry.native_3_2 || !sony.geometry.linear_ycbcr {
        return None;
    }
    let (w, h) = raw.developed_size();
    shading_vignette(&sony.shading.table.value?, SONY_LINEAR_SHADING_SHARE, w as f64, h as f64)
}

/// [`sony_shading`]'s correction from the table `t` over a `w` × `h` frame, centred: `share` of the table's stops.
fn shading_vignette(t: &[i16; 16], share: f64, w: f64, h: f64) -> Option<lightcraft_develop::EmbeddedVignette> {
    let ev: [f64; 16] = t.map(|v| f64::from(v) / SONY_SHADING_PER_EV * share);
    let falls = ev.windows(2).any(|p| p[1] < p[0] - 0.02);
    if !(w >= 2.0 && h >= 2.0) || ev[0].abs() > 0.02 || falls || ev[15] > 3.0 || ev[15] <= 0.0 {
        return None;
    }
    // radius 1 = the corner (a FixVignetteRadial's radius is in long edges)
    let radius = 0.5 * w.hypot(h) / w.max(h);
    let k = fit_radial_gain(1.0, |r2| {
        let x = r2.sqrt().clamp(0.0, 1.0) * 15.0;
        let i = (x.floor() as usize).min(14);
        Some(2f64.powf(ev[i] + (ev[i + 1] - ev[i]) * (x - i as f64)))
    })?;
    Some(lightcraft_develop::EmbeddedVignette { k: k.into(), center: lightcraft_geom::Point::new(0.5, 0.5), radius })
}

/// The Adobe Color look of the Camera Raw installed on this Mac, read once.
fn adobe_color_look() -> Option<Arc<crate::adobe_table::Look>> {
    static LOOK: std::sync::OnceLock<Option<Arc<crate::adobe_table::Look>>> = std::sync::OnceLock::new();
    LOOK.get_or_init(|| {
        adobe_standard_dirs().into_iter().find_map(|dir| {
            // …/CameraRaw/CameraProfiles/Adobe Standard → …/CameraRaw/Settings/Adobe/Profiles/Adobe Raw
            let path = dir.parent()?.parent()?.join("Settings/Adobe/Profiles/Adobe Raw/Adobe Color.xmp");
            let xmp = std::fs::read_to_string(path).ok()?;
            crate::adobe_table::look_from_xmp(&xmp).map(Arc::new)
        })
    })
    .clone()
}

/// Whether and how `raw` is developed as Camera Raw develops it: a raw without colour tags of its own whose camera
/// has Camera Raw's exposure ([`camera_raw_exposure_for`]) and its Adobe Standard profile installed.
/// `LIGHTCRAFT_ADOBE_BASE=0` turns it off (the look fitted to the camera's JPEG is used instead). A covered raw's white
/// balance tags are filled in as Camera Raw reads them ([`camera_raw_white`]). A raw of a camera with the profile but
/// no exposure yet is offered to the JPEG estimate ([`crate::exposure_estimate::offer`]) and develops as before.
fn camera_raw_base(raw: &mut lightcraft_raw::RawImage, bytes: &[u8], forced: Option<f64>) -> Option<CameraRawBase> {
    if adobe_base_off() {
        return None;
    }
    if raw.format == lightcraft_raw::RawFormat::Dng {
        return camera_raw_base_dng(raw, forced);
    }
    if !crate::camera_preview::file_local_look(raw.format) || lightcraft_raw::color::has_matrix(&raw.color) {
        return None;
    }
    let model = raw.metadata.model.clone()?;
    let make = raw.metadata.make.clone();
    let found = camera_raw_exposure_for(raw, forced);
    // a camera without an exposure, or with one estimated from too few frames yet, offers this frame to the estimate
    if found.is_none_or(|(_, source)| source == ESTIMATED) && exposure_source_on("estimated") && adobe_standard_profile(make.as_deref(), &model).is_some() {
        crate::exposure_estimate::offer(raw, bytes);
    }
    let exposure = found?.0 + exposure_trial();
    let profile = adobe_standard_profile(make.as_deref(), &model)?;
    camera_raw_white(raw.format, raw.cpp, &model, &mut raw.color, raw.wb_multipliers, bytes);
    Some(CameraRawBase { profile, exposure, look: adobe_color_look() })
}

/// [`camera_raw_base`] for a DNG: Camera Raw renders a mosaic DNG of a camera it has an Adobe Standard profile for with
/// that profile and the Adobe Color look, at the file's own `BaselineExposure` (Adobe DNG Converter's output and in-camera
/// DNGs alike: the DJI Air 2S's and the Pentax 645D's read "Adobe Standard" in Camera Raw 19, Dec 2026), so nothing is
/// added to the exposure. A linear DNG (Apple ProRAW, merges, denoised copies) keeps its own profile, as does one with a
/// gain table map (ProRAW's local tone mapping belongs to its embedded profile).
fn camera_raw_base_dng(raw: &lightcraft_raw::RawImage, forced: Option<f64>) -> Option<CameraRawBase> {
    if raw.cpp != 1 || raw.color.profile.gain_table_map.is_some() || !lightcraft_raw::color::has_matrix(&raw.color) {
        return None;
    }
    let model = raw.metadata.model.as_deref()?;
    let profile = adobe_standard_profile(raw.metadata.make.as_deref(), model)?;
    Some(CameraRawBase { profile, exposure: forced.unwrap_or(0.0) + exposure_trial(), look: adobe_color_look() })
}

/// Camera Raw's base curve for a profile without a tone curve of its own (Adobe Standard), as the profile curve of
/// Lightroom's chain ([`lightcraft_pipeline::proraw`]): display-linear outputs at 128 inputs from 2⁻¹² to 1, evenly
/// spaced in log2. Fitted to Camera Raw 18 renders of twelve Canon raws in Adobe Standard without lens corrections
/// (Dec 12 2026): with Adobe's matrices, tables and baseline exposure the renders agree to 1.3 codes on average.
const CAMERA_RAW_BASE: [f32; 128] = [
    0.000405438, 0.000432881, 0.000462181, 0.000493465, 0.000526866, 0.000562527, 0.000600603, 0.000641256,
    0.00068466, 0.000731002, 0.000780481, 0.000833309, 0.000889713, 0.000949935, 0.00101423, 0.00108288,
    0.00115618, 0.00123444, 0.00131799, 0.0014072, 0.00150245, 0.00160415, 0.00171273, 0.00182865,
    0.00195243, 0.00208458, 0.00222568, 0.00231895, 0.00236646, 0.00241587, 0.00250266, 0.00258534,
    0.00267355, 0.00279724, 0.00288044, 0.00298579, 0.0031071, 0.00322933, 0.0033869, 0.00353794,
    0.00368377, 0.003829, 0.00401987, 0.00421212, 0.00441793, 0.00464978, 0.0048606, 0.0051312,
    0.00543732, 0.00576108, 0.00614843, 0.00654895, 0.0069906, 0.00748543, 0.00794672, 0.00852867,
    0.00916459, 0.00982932, 0.0105869, 0.0114926, 0.0124319, 0.0133886, 0.0145314, 0.0157958,
    0.0171591, 0.0186091, 0.0201161, 0.0221521, 0.0242625, 0.0264195, 0.0288806, 0.031465,
    0.0343446, 0.03751, 0.0408454, 0.0446052, 0.0486986, 0.0531107, 0.0578189, 0.0633064,
    0.0693916, 0.0759969, 0.0830004, 0.0911113, 0.0995696, 0.108574, 0.118394, 0.129131,
    0.140863, 0.15366, 0.167589, 0.182725, 0.199106, 0.2167, 0.235503, 0.255537,
    0.276531, 0.298434, 0.321199, 0.344701, 0.3691, 0.394136, 0.419728, 0.446148,
    0.472793, 0.499759, 0.527019, 0.554421, 0.582705, 0.612008, 0.641583, 0.668899,
    0.696689, 0.724624, 0.752063, 0.777578, 0.800732, 0.825834, 0.852715, 0.880038,
    0.89344, 0.905022, 0.918699, 0.938924, 0.957089, 0.977262, 0.993625, 0.9995,
];

/// The tone of a raw developed as Camera Raw develops it: [`CAMERA_RAW_BASE`] in Lightroom's chain at the total
/// baseline exposure `baseline_ev`, with the look's point curve (`None`: no look, an identity curve).
fn camera_raw_tone(baseline_ev: f32, pixels: &[[f32; 3]], look_curve: Option<&[[f32; 2]]>) -> Option<lightcraft_pipeline::proraw::ProRawTone> {
    use lightcraft_pipeline::proraw::{ProRawTone, lr_key};
    let last = (CAMERA_RAW_BASE.len() - 1) as f32;
    let knots = CAMERA_RAW_BASE.iter().enumerate().map(|(i, y)| [2f32.powf(-12.0 + 12.0 * i as f32 / last), *y]).collect();
    let tone = ProRawTone::new(knots, baseline_ev, None)?;
    let key = lr_key(pixels, tone.baseline_exposure());
    tone.with_key(key).with_look_curve(look_curve.map_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]], <[_]>::to_vec))
}

fn adobe_standard_white(make: Option<&str>, model: &str, color: &lightcraft_raw::ColorData, wb_multipliers: Option<[f32; 3]>) -> Option<lightcraft_color::Xy> {
    if color.as_shot_white_xy.is_none() && color.as_shot_neutral.is_none() && wb_multipliers.is_none_or(|m| m.iter().any(|v| !(*v > 0.0 && v.is_finite()))) {
        return None;
    }
    let found = adobe_standard_profile(make, model)?;
    let c = lightcraft_raw::ColorData {
        illuminant: found.color.illuminant,
        color_matrix: found.color.color_matrix,
        // (the unit's calibration, as Camera Raw reads it, when the raw's tags have none yet: [`unit_calibration`])
        camera_calibration: match color.camera_calibration {
            [None, None] => unit_calibration(model, color.kelvin_presets.as_ref(), || None).map_or([None, None], |m| [Some(m), Some(m)]),
            own => own,
        },
        analog_balance: color.analog_balance,
        as_shot_neutral: color.as_shot_neutral,
        as_shot_white_xy: color.as_shot_white_xy,
        ..Default::default()
    };
    Some(lightcraft_raw::color::as_shot_white_of(&c, wb_multipliers))
}

/// (LightCraft Classic) A DNG's colour tags as Camera Raw reads its white balance: Camera Raw takes its installed Adobe
/// Standard profile of the camera over the file's own matrices (the DJI Air 2S's and the Pentax 645D's DNGs read
/// 5450 K / +14 and 5300 K / +25 there, against 5161 K / -7 and 5397 K / +11 through their own; Dec 2026), keeping
/// the file's neutral, analog balance and calibration. `None` when there is no such profile (Apple ProRAW).
fn dng_adobe_standard(make: Option<&str>, model: &str, color: &lightcraft_raw::ColorData) -> Option<Box<lightcraft_raw::ColorData>> {
    let found = adobe_standard_profile(make, model)?;
    Some(Box::new(lightcraft_raw::ColorData {
        illuminant: found.color.illuminant,
        color_matrix: found.color.color_matrix,
        forward_matrix: found.color.forward_matrix,
        camera_calibration: color.camera_calibration,
        analog_balance: color.analog_balance,
        as_shot_neutral: color.as_shot_neutral,
        as_shot_white_xy: color.as_shot_white_xy,
        ..Default::default()
    }))
}

/// The white balance a DNG of a raw's camera RGB (Photo Merge) declares so that it shows as its source does
/// ([`WbScaleOf::dng_white`]).
pub(crate) enum DngWhite {
    /// Colour tags with the camera's measured matrices: the DNG reads every white through them, as the source does.
    Matrices(Box<lightcraft_raw::ColorData>),
    /// The white the source's scale shows at As Shot.
    At(lightcraft_color::Xy),
}

impl WbScaleOf {
    pub(crate) fn new(
        format: lightcraft_raw::RawFormat,
        color: &lightcraft_raw::ColorData,
        wb_multipliers: Option<[f32; 3]>,
        meta: &lightcraft_meta::Metadata,
    ) -> Self {
        let own_matrix = lightcraft_raw::color::has_matrix(color);
        let fitted = crate::camera_preview::file_local_look(format) && !own_matrix;
        let model = meta.model.as_deref().filter(|_| fitted);
        let camera = model.and_then(|model| lightcraft_raw::spectral::find(meta.make.as_deref(), model));
        let presets = camera.is_none() && model.is_some_and(|model| lightcraft_raw::kelvin_presets::covers(meta.make.as_deref(), model));
        // (LightCraft Classic) a camera developed on Camera Raw's base reads in Kelvin too, as it does there (the
        // catalog decides the same through `kelvin_camera`); its edits from before, on the relative scale, still
        // read as they did (`legacy_relative`)
        let base = camera.is_none() && !presets && model.is_some_and(|model| camera_raw_base_covers(meta.make.as_deref(), model));
        // (LightCraft Classic) Lightroom's own Kelvin scale when its Adobe Standard profile of this camera is
        // installed: the as-shot white through Adobe's matrices, so a Temperature means what it means there
        // For Sony M / S ARWs the converter folds the recorded balance into AnalogBalance.
        // The unit multipliers then give the shot white through the adjusted matrices (#4078).
        let as_shot = usable_balance(color).or(wb_multipliers);
        let adobe = model.filter(|_| camera.is_some() || presets || base).and_then(|model| adobe_standard_white(meta.make.as_deref(), model, color, as_shot));
        let camera = if adobe.is_some() { None } else { camera };
        let scale_white = match camera {
            _ if adobe.is_some() => adobe,
            Some(c) => lightcraft_raw::spectral::as_shot_white_through(c, color, as_shot),
            None if presets => lightcraft_raw::kelvin_presets::as_shot_white(color, as_shot),
            None => None,
        };
        let covered = camera.is_some() || presets || adobe.is_some();
        let kelvin_tags = (format == lightcraft_raw::RawFormat::Dng && own_matrix)
            .then(|| meta.model.as_deref().and_then(|model| dng_adobe_standard(meta.make.as_deref(), model, color)))
            .flatten();
        let scale_white = match &kelvin_tags {
            Some(tags) => Some(lightcraft_raw::color::as_shot_white_of(tags, wb_multipliers)),
            None => scale_white,
        };
        WbScaleOf { own_matrix, relative: fitted && !covered, legacy_relative: fitted && covered, scale_white, camera, kelvin_tags }
    }

    /// This scale read through the file's own colour alone (a DNG developed with a camera profile chosen for it: the
    /// profile's matrices are the colour, so they give the scale too).
    pub(super) fn own_colour_only(self) -> Self {
        match self.kelvin_tags {
            Some(_) => WbScaleOf { kelvin_tags: None, scale_white: None, ..self },
            None => self,
        }
    }

    /// The colour tags a Kelvin-scale white names a camera neutral through, when they are not the file's own
    /// (`lightcraft_pipeline::CameraColor::kelvin_tags`).
    pub(super) fn kelvin_tags(&self) -> Option<&lightcraft_raw::ColorData> {
        self.kelvin_tags.as_deref()
    }

    /// This scale (a raw's, with an imported camera profile's colour model) on the white-balance scale `own` (the
    /// same raw's with its own colour) gives: relative, or Kelvin edited on the relative scale before. The matrices,
    /// and so the colour and the as-shot reading, stay this scale's.
    pub(super) fn keeping_classification_of(self, own: &WbScaleOf) -> Self {
        WbScaleOf { relative: own.relative, legacy_relative: own.legacy_relative, ..self }
    }

    /// What a DNG of this raw's camera RGB declares so that it shows the white balance as this scale does: the
    /// camera's measured matrices when they give the scale, else the white the scale shows at As Shot (the presets'
    /// reading; 6500 K / 0 on the relative scale; else `own`, the white the file's tags give).
    pub(crate) fn dng_white(&self, color: &lightcraft_raw::ColorData, own: lightcraft_color::Xy) -> DngWhite {
        if let Some(camera) = self.camera {
            let mut c = lightcraft_raw::ColorData { profile: Default::default(), kelvin_presets: None, ..color.clone() };
            if camera.fill(&mut c) {
                return DngWhite::Matrices(Box::new(c));
            }
        }
        if self.relative {
            return DngWhite::At(lightcraft_color::cct::temp_tint_to_xy(6500.0, 0.0));
        }
        DngWhite::At(self.scale_white.unwrap_or(own))
    }
    /// The as-shot temperature and tint on the file's scale: the relative scale's reference, the white through
    /// the measured matrices or the presets, else `own` (the white the file's own tags give). Whole numbers, as the
    /// catalog keeps them. A covered camera whose file names no white (no multipliers, or no presets) falls back to
    /// `own`, D65.
    /// (LightCraft Classic) Read as Camera Raw reads it: the DNG SDK's temperature and tint
    /// ([`lightcraft_color::dng_temp`]), the temperature on the Temperature slider's step and the tint whole.
    pub(super) fn as_shot(&self, own: lightcraft_color::Xy) -> (f64, f64) {
        if self.relative {
            return (6500.0, 0.0);
        }
        let (t, tint) = lightcraft_color::dng_temp::xy_to_temp_tint(self.scale_white.unwrap_or(own));
        (lightcraft_color::dng_temp::camera_raw_temperature(t), tint.round())
    }
}

/// The as-shot white `xy` (read from the file's tags or its multipliers) unless the samples were balanced before
/// they reached us ([`lightcraft_raw::ColorData::balanced_with`], Sony M / S ARWs): then the white they were balanced
/// to, through `color`'s matrices, explicit as-shot tags first. [`WbScaleOf`] does this through the camera's measured
/// matrices; this covers an imported camera profile's, where the scale has no white of its own (issue #4078).
/// It sets As Shot only: under a camera profile the picture is still developed for `xy`
/// ([`lightcraft_pipeline::CameraColor::developed_for`]), so the converter must not set `balanced_with` before
/// that follows.
pub(super) fn balanced_white(color: &lightcraft_raw::ColorData, xy: lightcraft_color::Xy) -> lightcraft_color::Xy {
    match usable_balance(color) {
        Some(m) => lightcraft_raw::color::as_shot_white_of(color, Some(m)),
        None => xy,
    }
}

/// The multipliers a pre-balanced raw's samples were balanced with, when every gain is positive and finite.
fn usable_balance(color: &lightcraft_raw::ColorData) -> Option<[f32; 3]> {
    color.balanced_with.filter(|m| m.iter().all(|v| *v > 0.0 && v.is_finite()))
}

/// The raw's gain table map with where its developed picture (the default crop, oriented) sits in
/// the active area: rendered when the photo's "Camera local tone mapping" option is on.
fn local_tone(raw: &lightcraft_raw::RawImage) -> Option<Arc<lightcraft_pipeline::local_tone::LocalTone>> {
    let map = raw.color.profile.gain_table_map.clone()?;
    let a = raw.active_area;
    let (aw, ah) = (a.width.max(1) as f64, a.height.max(1) as f64);
    let c = raw.develop_crop(a.width, a.height);
    let rect = [c.x as f64 / aw, c.y as f64 / ah, c.width as f64 / aw, c.height as f64 / ah];
    let placement = lightcraft_raw::gaintable::SourcePlacement { rect, orientation: raw.orientation };
    Some(Arc::new(lightcraft_pipeline::local_tone::LocalTone { map, placement }))
}

/// The semantic masks of a DNG that AI masks understand, over the developed image (default crop,
/// oriented like it). Person mattes without a confidently selected pixel are left out (the
/// Subject mask then falls back to its heuristic); a sky matte counts even when empty (no sky).
fn dng_mattes(bytes: &[u8], raw: &lightcraft_raw::RawInfo) -> Option<Arc<lightcraft_pipeline::masks::Mattes>> {
    use lightcraft_pipeline::masks::{MatteKind, Mattes};
    use lightcraft_raw::semantic::SemanticMaskExt;
    if raw.format != lightcraft_raw::RawFormat::Dng {
        return None;
    }
    let mut mattes = Mattes::default();
    for m in lightcraft_raw::semantic_masks(bytes) {
        let Some(kind) = matte_kind(&m.name) else { continue };
        let Some(img) = m.developed(raw.active_area, raw.crop) else { continue };
        if kind != MatteKind::Sky && !img.data.iter().any(|&v| v >= 128) {
            continue;
        }
        mattes.push(kind, img.into_oriented(raw.orientation));
    }
    (!mattes.is_empty()).then(|| Arc::new(mattes))
}

/// What a semantic mask selects, by its `SemanticName`: Apple's (iPhone ProRAW) are named after
/// their auxiliary image types, `urn:com:apple:photo:<year>:aux:<type>`. Other names: `None`.
fn matte_kind(name: &str) -> Option<lightcraft_pipeline::masks::MatteKind> {
    use lightcraft_pipeline::masks::MatteKind::*;
    let kind = name.strip_prefix("urn:com:apple:photo:")?.rsplit(':').next()?;
    Some(match kind {
        "semanticskymatte" => Sky,
        "semanticskinmatte" => Skin,
        "semantichairmatte" => Hair,
        "semanticteethmatte" => Teeth,
        "semanticglassesmatte" => Glasses,
        "portraiteffectsmatte" => Person,
        _ => return None,
    })
}

/// A DNG `ProfileToneCurve` (linear in, linear out, 1.0 = white after exposure compensation) as the
/// finish stage's camera tone curve: 32 knots, log-spaced over 12 stops below white; above white
/// the camera tone's shoulder continues it.
pub(crate) fn dng_tone_curve(curve: &lightcraft_raw::profile::ToneCurve) -> Option<lightcraft_pipeline::tone::CameraTone> {
    use lightcraft_raw::profile::ToneCurveEval;
    let knots: [[f32; 2]; 32] = std::array::from_fn(|i| {
        let x = 2f32.powf(-12.0 + 12.0 * i as f32 / 31.0);
        [x, curve.eval(x).min(0.9995)]
    });
    lightcraft_pipeline::tone::CameraTone::new(knots)
}

/// Apple ProRAW: a DNG whose EXIF `Make` is Apple and that carries a `ProfileToneCurve`, the one
/// camera Lightroom's tone operators were measured on (`lightcraft_pipeline::proraw`).
pub(crate) fn is_apple_proraw(raw: &lightcraft_raw::RawImage) -> bool {
    raw.format == lightcraft_raw::RawFormat::Dng
        && raw.color.profile.tone_curve.is_some()
        && raw.metadata.make.as_deref().is_some_and(|m| m.trim().eq_ignore_ascii_case("apple"))
}

/// Apple ProRAW's `ProfileToneCurve` for Lightroom's tone chain: [`PRORAW_TONE_KNOTS`] knots
/// (within 0.03 L* of its 257-point curve), log-spaced over 12 stops below white, with the file's
/// BaselineExposure `baseline_ev` and the Contrast key of its decoded `pixels` (scene-linear, with
/// that exposure in them). `None` for any other raw.
///
/// [`PRORAW_TONE_KNOTS`]: lightcraft_pipeline::proraw::PRORAW_TONE_KNOTS
pub(crate) fn proraw_tone(raw: &lightcraft_raw::RawImage, baseline_ev: f32, pixels: &[[f32; 3]]) -> Option<lightcraft_pipeline::proraw::ProRawTone> {
    use lightcraft_pipeline::proraw::{PRORAW_TONE_KNOTS, ProRawTone, lr_key};
    use lightcraft_raw::profile::ToneCurveEval;
    let curve = raw.color.profile.tone_curve.as_ref().filter(|_| is_apple_proraw(raw))?;
    let last = (PRORAW_TONE_KNOTS - 1) as f32;
    let knots = (0..PRORAW_TONE_KNOTS)
        .map(|i| {
            let x = 2f32.powf(-12.0 + 12.0 * i as f32 / last);
            [x, curve.eval(x).min(0.9995)]
        })
        .collect();
    let tone = ProRawTone::new(knots, baseline_ev, None)?;
    let key = lr_key(pixels, tone.baseline_exposure());
    Some(tone.with_key(key))
}

/// A raw's `OpcodeList3`.
fn list3(raw: &mut lightcraft_raw::RawImage) -> &mut Vec<lightcraft_raw::Opcode> {
    &mut raw.opcodes.list3
}

/// `fit(raw, embedded)` with a DNG's lens opcodes `ops` back in `raw`'s `OpcodeList3` (`list3`), as its preview has
/// them applied, and the list as it was afterwards. With the opcodes restored the proxy already includes the
/// vignetting, so `embedded` is `None` then (else `lens`): every tone fit of one photo sees the same proxy.
fn with_dng_lens_ops<R, L, T>(
    raw: &mut R,
    ops: Option<&Vec<lightcraft_raw::Opcode>>,
    lens: Option<&L>,
    list3: fn(&mut R) -> &mut Vec<lightcraft_raw::Opcode>,
    fit: impl FnOnce(&mut R, Option<&L>) -> T,
) -> T {
    let removed = ops.map(|ops| std::mem::replace(list3(raw), ops.clone()));
    let embedded = if removed.is_some() { None } else { lens };
    let out = fit(raw, embedded);
    if let Some(ops) = removed {
        *list3(raw) = ops;
    }
    out
}

/// The tone a raw's starting look gets from its camera: `look` (the tone of the look fitted to the camera JPEG),
/// `curve` (the colour model's own tone curve: the file's, or with an imported camera profile, the profile's) and
/// `kept` (the photo's own tone, kept for a profile without a curve). With a camera profile (`profile`), its curve
/// comes first, then the kept tone, and the fitted look's only last: the look was fitted without the profile, so it
/// must not replace the profile's curve or the contrast kept for it. Without one, the fitted look leads as before.
fn camera_tone_of<T>(profile: bool, look: Option<T>, curve: Option<T>, kept: Option<T>) -> Option<T> {
    if profile { curve.or(kept).or(look) } else { look.or(curve).or(kept) }
}

#[cfg(test)]
mod camera_tone_tests {
    use super::camera_tone_of;

    /// CodeRabbit on #1063: with an imported camera profile, a fitted camera look's tone replaced the profile's own
    /// tone curve and the tone kept for a profile without one. Without a profile the order is unchanged.
    #[test]
    fn a_camera_profiles_curve_and_kept_tone_come_before_the_fitted_look() {
        assert_eq!(camera_tone_of(true, Some("look"), Some("profile"), Some("kept")), Some("profile"));
        assert_eq!(camera_tone_of(true, Some("look"), None, Some("kept")), Some("kept"));
        assert_eq!(camera_tone_of(true, Some("look"), None, None), Some("look"));
        assert_eq!(camera_tone_of(false, Some("look"), Some("file"), Some("kept")), Some("look"));
        assert_eq!(camera_tone_of(false, None, Some("file"), Some("kept")), Some("file"));
        assert_eq!(camera_tone_of::<&str>(false, None, None, None), None);
    }
}

#[cfg(test)]
mod wb_scale_tests {
    use super::WbScaleOf;

    /// CodeRabbit on #1063: a raw edited on the relative white-balance scale (no colour matrices, none measured for
    /// its camera) turned to Kelvin once an imported camera profile's matrices replaced its colour, so its existing
    /// edits (6500 K / 0 = as shot) were read as absolute temperatures, and the catalog and quick previews still
    /// used the relative scale. The profile's matrices stay; the scale is the file's.
    #[test]
    fn a_camera_profile_keeps_a_relative_white_balance_relative() {
        let format = lightcraft_raw::RawFormat::Cr3;
        let meta = lightcraft_meta::Metadata::default();
        let own_color = lightcraft_raw::ColorData::default();
        let own = WbScaleOf::new(format, &own_color, Some([2.0, 1.0, 1.5]), &meta);
        assert!(own.relative && !own.own_matrix, "a matrix-less raw of an unmeasured camera is relative");
        let m = lightcraft_color::Mat3([[0.9, 0.1, 0.0], [0.1, 0.8, 0.1], [0.0, 0.2, 0.8]]);
        let profiled = lightcraft_raw::ColorData { illuminant: [21, 0], color_matrix: [Some(m), None], ..Default::default() };
        let with = WbScaleOf::new(format, &profiled, Some([2.0, 1.0, 1.5]), &meta);
        assert!(!with.relative, "the profile's matrices alone would make it Kelvin");
        let kept = with.keeping_classification_of(&own);
        assert!(kept.relative && !kept.legacy_relative && kept.own_matrix, "relative, with the profile's matrices");
        assert_eq!(kept.as_shot(lightcraft_color::Xy { x: 0.3127, y: 0.329 }), (6500.0, 0.0));
    }
}

#[cfg(test)]
mod lens_ops_tests {
    use lightcraft_raw::Opcode;

    use super::with_dng_lens_ops;

    fn same(v: &mut Vec<Opcode>) -> &mut Vec<Opcode> {
        v
    }

    /// Both tone fits of a DNG (the kept tone for a camera profile without a curve, and the starting colour) see its
    /// lens opcodes restored and no embedded lens; the list is as it was afterwards (CodeRabbit on #1063: the
    /// kept-tone fit ran without the opcodes and with the embedded lens).
    #[test]
    fn a_dngs_tone_fit_sees_its_lens_opcodes_and_no_embedded_lens() {
        let vignette = Opcode::FixVignetteRadial { k: [0.1, 0.0, 0.0, 0.0, 0.0], center: [0.5, 0.5] };
        let ops = vec![vignette.clone()];
        let mut list: Vec<Opcode> = Vec::new();
        let lens = 7;
        let seen = with_dng_lens_ops(&mut list, Some(&ops), Some(&lens), same, |l, embedded| (l.clone(), embedded.copied()));
        assert_eq!(seen, (vec![vignette], None), "the opcodes are in, the embedded lens is not");
        assert!(list.is_empty(), "the list is as it was");
        let seen = with_dng_lens_ops(&mut list, None, Some(&lens), same, |l, embedded| (l.len(), embedded.copied()));
        assert_eq!(seen, (0, Some(7)), "without DNG lens opcodes the embedded lens is used");
    }
}

#[cfg(test)]
mod camera_raw_tests {
    use super::*;

    /// A catalog photo with no make recorded still finds its camera's per-camera keys and lookups: the make is taken
    /// from the camera's name where it divides into a make and model that are covered, as `kelvin_camera` does.
    #[test]
    fn a_camera_name_without_a_make_divides_where_the_camera_is_covered() {
        fn covers(make: Option<&str>, model: &str) -> bool {
            matches!((make, model), (Some("FUJIFILM"), "X-T5") | (Some("NIKON CORPORATION"), "NIKON Z 8") | (Some("Canon"), "Canon EOS R5m2"))
        }
        fn split(camera: &str) -> Option<(&str, &str)> {
            split_camera(camera, covers).map(|at| (camera[..at].trim_end(), camera[at..].trim()))
        }
        assert_eq!(split("FUJIFILM X-T5"), Some(("FUJIFILM", "X-T5")));
        assert_eq!(split("NIKON CORPORATION NIKON Z 8"), Some(("NIKON CORPORATION", "NIKON Z 8")), "a make of several words");
        assert_eq!(split("Canon Canon EOS R5m2"), Some(("Canon", "Canon EOS R5m2")), "a model that names its maker");
        assert_eq!(split("FUJIFILM  X-T5"), Some(("FUJIFILM", "X-T5")), "extra spaces between them");
        assert_eq!(split("SONY ILCE-7M4"), None, "a camera that is covered nowhere");
        assert_eq!(split("X-T5"), None, "one word has no make");
        // with nothing covered (no Camera Raw data in tests), a photo without a make keeps its whole name as the model
        let mut p = lightcraft_catalog::Photo::new(
            lightcraft_catalog::PhotoId(1),
            lightcraft_catalog::Source::File { path: "/p/a.RAF".into() },
            "a.RAF",
            "RAF",
            8,
            8,
            "2026-01-01",
        );
        p.meta.camera = " FUJIFILM X-T5 ".into();
        assert_eq!(make_model(&p), (None, "FUJIFILM X-T5"));
        p.meta.make = "FUJIFILM".into();
        assert_eq!(make_model(&p), (Some("FUJIFILM"), "X-T5"));
    }

    #[test]
    fn adobe_exposure_steps_with_the_iso_and_is_unknown_for_other_cameras() {
        let canon = |model: &str, iso: u32| camera_raw_exposure(Some("Canon"), model, Some(iso), false);
        assert_eq!(canon("Canon EOS R5m2", 100), Some(0.196));
        assert_eq!(canon("Canon EOS R5m2", 200), Some(0.377));
        assert_eq!(canon("Canon EOS R5m2", 6400), Some(0.191));
        assert_eq!(canon("Canon EOS R5 C", 800), Some(0.431));
        assert_eq!(canon("Canon EOS R5 C", 3200), Some(0.281));
        // below the lowest measured ISO: the lowest one's
        assert_eq!(canon("Canon EOS R5 C", 50), Some(0.436));
        assert_eq!(canon("Canon EOS R6", 100), None);
        // a camera measured per ISO needs the ISO; one value for every ISO does not
        assert_eq!(camera_raw_exposure(Some("Canon"), "Canon EOS R5 C", None, false), None);
        assert_eq!(camera_raw_exposure(Some("SONY"), "ILCE-7", None, false), Some(0.358));
    }

    #[test]
    fn fujifilm_and_sony_take_adobes_values() {
        // Fujifilm: Adobe's own value less 0.5 (the RAF's exposure bias is the decoder's), any ISO
        assert_eq!(camera_raw_exposure(Some("FUJIFILM"), "X100VI", Some(125), false), Some(-0.70));
        assert_eq!(camera_raw_exposure(Some("FUJIFILM"), "X-T30 II", Some(6400), false), Some(-0.60));
        assert_eq!(camera_raw_exposure(Some("FUJIFILM"), "X-T4", Some(640), false), Some(-0.65));
        // another Fujifilm body: the X-T3 / X-T4 value; a name alone is not enough
        assert_eq!(camera_raw_exposure(Some("FUJIFILM"), "X-S20", Some(400), false), Some(-0.65));
        assert!(camera_raw_exposure_of(Some("FUJIFILM"), "X-S20").is_some_and(|e| e.needs_bias));
        assert!(camera_raw_exposure_of(Some("FUJIFILM"), "X-T4").is_some_and(|e| !e.needs_bias));
        // older bodies follow another rule (their dynamic-range setting), FinePix compacts too
        assert!(camera_raw_exposure_of(Some("FUJIFILM"), "X-T2").is_none());
        assert!(camera_raw_exposure_of(Some("FUJIFILM"), "FinePix S5Pro").is_none());
        assert_eq!(camera_raw_exposure(Some("Canon"), "X100VI", Some(400), false), None);
        // Sony: the downsized linear raws have their own value, a body without one has none for them
        assert_eq!(camera_raw_exposure(Some("SONY"), "ILCE-7M4", Some(3200), false), Some(0.35));
        assert_eq!(camera_raw_exposure(Some("SONY"), "ILCE-7M4", Some(3200), true), Some(0.397));
        assert_eq!(camera_raw_exposure(Some("SONY"), "ILCE-7", Some(800), true), None);
        assert_eq!(camera_raw_exposure(Some("SONY"), "ILCE-7RM5", Some(800), false), None);
    }

    #[test]
    fn a_sony_unit_is_calibrated_as_dng_converter_calibrates_it() {
        // 6000 K presets of the measured files and DNG Converter's CameraCalibration for them (red, blue)
        for (model, preset, want) in [
            ("ILCE-7M4", [2725.0, 1024.0, 1508.0], [0.9425, 0.9927]),
            ("ILCE-7M4", [2747.0, 1024.0, 1502.0], [0.9349, 0.9964]),
            ("ILCE-7", [2552.0, 1024.0, 1436.0], [1.027, 0.9406]),
        ] {
            let got = sony_calibration(sony_calibration_reference(model).unwrap(), preset).unwrap();
            assert!((got[0] - want[0]).abs() < 5e-4 && (got[1] - want[1]).abs() < 5e-4, "{model} {got:?}");
        }
        assert_eq!(sony_calibration_reference("ILCE-7RM5"), None);
        assert_eq!(sony_calibration([2.508, 1.462], [1024.0, 1024.0, 1508.0]), None, "far from the reference");
    }

    #[test]
    fn sony_shading_is_its_table_in_stops() {
        // DSC08411 (ILCE-7M4, FE 50mm F1.8 at f/4.5): 0 at the centre, 4208 (0.48 stops) at the corner; half of it
        let t = [0, 32, 80, 176, 304, 480, 704, 960, 1232, 1536, 1872, 2224, 2608, 3072, 3632, 4208];
        let v = shading_vignette(&t, 0.5, 4608.0, 3072.0).expect("a correction");
        assert!((v.radius - 0.5 * 4608f64.hypot(3072.0) / 4608.0).abs() < 1e-12);
        for (j, want) in t.iter().enumerate() {
            let r2 = (j as f64 / 15.0).powi(2);
            let ev = radial_gain(&v.k.coefficients(), r2).log2();
            assert!((ev - 0.5 * f64::from(*want) / SONY_SHADING_PER_EV).abs() < 0.02, "sample {j}: {ev}");
        }
        // not a correction: falling, or no table at all
        let mut falling = t;
        falling[15] = 1000;
        assert_eq!(shading_vignette(&falling, 1.0, 4608.0, 3072.0), None);
        assert_eq!(shading_vignette(&[0; 16], 1.0, 4608.0, 3072.0), None);
    }

    #[test]
    fn camera_raw_vignette_is_the_gain_to_the_fitted_power() {
        let mut v = lightcraft_develop::EmbeddedVignette { k: [0.9, -0.4, 0.6, 0.0, 0.0].into(), center: lightcraft_geom::Point::new(0.5, 0.5), radius: 0.6 };
        let before = v;
        camera_raw_vignette(&mut v, 2.0 / 3.0);
        assert_ne!(v.k, before.k);
        let gain = |k: &[f64; 5], r: f64| 1.0 + (0..5).map(|i| k[i] * r.powi(2 * i as i32 + 2)).sum::<f64>();
        for r in [0.2, 0.5, 0.8, 1.0] {
            let want = gain(&before.k.coefficients(), r).powf(CAMERA_RAW_VIGNETTE);
            assert!((gain(&v.k.coefficients(), r) - want).abs() < 0.01, "at {r}: {} against {want}", gain(&v.k.coefficients(), r));
        }
        // no correction stays none
        let mut none = lightcraft_develop::EmbeddedVignette { k: [0.0; 5].into(), ..before };
        camera_raw_vignette(&mut none, 1.0);
        assert_eq!(none.k, [0.0; 5].into());
    }

    #[test]
    fn a_canon_cr2_is_read_against_its_stated_white_as_dng_converter_writes_it() {
        // Adobe DNG Converter 18 on EOS 80D CR2s: BaselineExposure log2((white − black) / (11892 − black)), to 0.01
        assert_eq!(canon_cr2(0.0, 11892.0, 2048.0, 14338.0, 0.0), Some(0.32), "ISO 100..1250");
        assert_eq!(canon_cr2(0.0, 11892.0, 512.0, 11892.0, 0.0), Some(0.0), "a white at the nominal one");
        assert_eq!(canon_cr2(0.0, 11892.0, 2048.0, 10749.0, 0.0), Some(-0.18), "below it");
        assert_eq!(canon_cr2(0.0, 11892.0, 512.0, 14338.0, 0.0), Some(0.28));
        // the decoder raising the white to 16383 with the difference as the file's exposure gives the same value
        let raised = ((16383.0 - 2048.0) / (14338.0 - 2048.0f64)).log2();
        assert_eq!(canon_cr2(0.0, 11892.0, 2048.0, 16383.0, raised), Some(0.32));
        // levels that make no sense: none
        assert_eq!(canon_cr2(0.0, 11892.0, 14338.0, 14338.0, 0.0), None);
        assert_eq!(canon_cr2(0.0, 1000.0, 2048.0, 14338.0, 0.0), None);
        let row = camera_raw_exposure_of(Some("Canon"), "Canon EOS 80D").expect("the 80D is measured");
        assert_eq!(row.cr2_white, Some(11892.0));
        assert_eq!(camera_raw_exposure(Some("Canon"), "Canon EOS 80D", Some(3200), false), Some(0.0));
        assert!(camera_raw_exposure_of(Some("Canon"), "Canon EOS R5m2").is_some_and(|r| r.cr2_white.is_none()), "CR3 bodies have no CR2 white");
    }

    #[test]
    fn only_a_mosaic_dng_with_its_own_matrices_can_take_camera_raws_base() {
        let raw = |cpp: usize, matrix: bool| {
            let area = lightcraft_raw::Rect::new(0, 0, 2, 2);
            let mut color = lightcraft_raw::ColorData::default();
            if matrix {
                color.color_matrix[0] = Some(lightcraft_raw::Mat3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]));
            }
            lightcraft_raw::RawImage {
                format: lightcraft_raw::RawFormat::Dng,
                width: 2,
                height: 2,
                cpp,
                data: lightcraft_raw::RawData::U16(vec![0; 4 * cpp]),
                cfa: None,
                bits: 14,
                black: Default::default(),
                white: vec![16383.0],
                active_area: area,
                crop: area,
                orientation: Default::default(),
                color,
                wb_multipliers: None,
                linearized: false,
                pixel_aspect: 1.0,
                opcodes: Default::default(),
                metadata: lightcraft_raw::Metadata { make: Some("Canon".into()), model: Some("Canon EOS R5m2".into()), ..Default::default() },
                lens_metadata: Default::default(),
            }
        };
        // a linear DNG (ProRAW, merges, denoised copies) and one without colour matrices keep their own rendering,
        // whatever profiles are installed
        assert!(camera_raw_base_dng(&raw(3, true), None).is_none());
        assert!(camera_raw_base_dng(&raw(1, false), None).is_none());
        let unnamed = lightcraft_raw::RawImage { metadata: Default::default(), ..raw(1, true) };
        assert!(camera_raw_base_dng(&unnamed, None).is_none(), "no model, no profile to look up");
    }

    #[test]
    fn the_base_curve_rises_to_white() {
        assert!(CAMERA_RAW_BASE.windows(2).all(|w| w[1] >= w[0]));
        assert!(CAMERA_RAW_BASE[0] >= 0.0 && CAMERA_RAW_BASE[127] > 0.999 && CAMERA_RAW_BASE[127] <= 1.0);
        let tone = camera_raw_tone(0.4, &[[0.18; 3]; 16], None).expect("a tone");
        assert_eq!(tone.look_curve(), Some(&[[0.0, 0.0], [1.0, 1.0]][..]), "no look installed: an identity curve, still Camera Raw's chain");
    }
}

#[cfg(test)]
mod unit_calibration_tests {
    use super::*;
    use lightcraft_raw::kelvin_presets::KelvinPresets;

    fn canon(daylight: [f32; 4]) -> KelvinPresets {
        let [r, g, _, b] = daylight;
        let (r, b) = (r / g, b / g);
        KelvinPresets::new([(3200.0, [r * 0.7, 1.0, b * 1.5]), (5200.0, [r, 1.0, b]), (7000.0, [r * 1.2, 1.0, b * 0.8])]).expect("presets")
    }

    fn fujifilm(d65_grb: [f32; 3]) -> KelvinPresets {
        let [g, r, b] = d65_grb;
        KelvinPresets::from_neutral_pair([1.2, 1.0, 2.8], [r / g, 1.0, b / g]).expect("presets")
    }

    fn diag(m: lightcraft_color::Mat3) -> [f64; 3] {
        [m.0[0][0], m.0[1][1], m.0[2][2]]
    }

    /// The calibration Camera Raw gives each unit, from the unit's own preset, is what Adobe DNG Converter wrote into
    /// these units' DNGs (`CameraCalibration1`, rounded to 4 places as it writes them; Dec 2026).
    #[test]
    fn canon_and_fujifilm_units_calibrate_as_adobe_dng_converter_does() {
        for (model, presets, want) in [
            ("Canon EOS R5m2", canon([1913.0, 1024.0, 1024.0, 1603.0]), [1.0037, 1.0, 0.9838]),
            ("Canon EOS R5 C", canon([1978.0, 1024.0, 1024.0, 1820.0]), [0.9965, 1.0, 1.0511]),
            ("X-T30 II", fujifilm([302.0, 616.0, 504.0]), [1.0179, 1.0, 0.9425]),
            ("X100VI", fujifilm([302.0, 605.0, 487.0]), [1.0165, 1.0, 1.0246]),
        ] {
            let got = diag(unit_calibration(model, Some(&presets), || None).unwrap_or_else(|| panic!("{model}: a calibration")));
            for i in 0..3 {
                assert!((got[i] - want[i]).abs() < 1.5e-3, "{model}: {got:?} against {want:?}");
            }
        }
    }

    /// Two EOS R7 units (their presets as the raws carry them): red by the Fluorescent preset, blue by Daylight, as
    /// DNG Converter wrote them.
    #[test]
    fn eos_r7_units_calibrate_red_by_fluorescent_and_blue_by_daylight() {
        for (daylight, fluorescent, want) in [
            ([1799.0, 1024.0, 1024.0, 1570.0], [1522.0, 1024.0, 1024.0, 2241.0], [1.0139, 1.0, 0.9822]),
            ([1783.0, 1024.0, 1024.0, 1618.0], [1511.0, 1024.0, 1024.0, 2294.0], [1.0213, 1.0, 0.9530]),
        ] {
            let [r, g, _, b] = fluorescent;
            let got = diag(unit_calibration("Canon EOS R7", Some(&canon(daylight)), || Some([r / g, 1.0, b / g])).expect("a calibration"));
            for i in 0..3 {
                assert!((got[i] - want[i]).abs() < 1e-4, "{got:?} against {want:?}");
            }
        }
        // (no Fluorescent preset: red by Daylight, as before)
        let got = diag(unit_calibration("Canon EOS R7", Some(&canon([1799.0, 1024.0, 1024.0, 1570.0])), || None).expect("a calibration"));
        assert!((got[0] - 1.779_8 * 1024.0 / 1799.0).abs() < 1e-9 && (got[2] - 0.9822).abs() < 1e-4, "{got:?}");
    }

    /// The Fluorescent record is found by the run of stated temperatures before it, wherever the colour data sits.
    #[test]
    fn a_canon_fluorescent_preset_is_found_in_the_raw() {
        let records: [u16; 25] = [
            1799, 1024, 1024, 1570, 5200, 2097, 1024, 1024, 1339, 7000, 1942, 1024, 1024, 1450, 6000, 1241, 1024, 1024, 2383, 3200, 1522,
            1024, 1024, 2241, 3723,
        ];
        let mut bytes = vec![7u8; 1001];
        bytes.extend(records.iter().flat_map(|w| w.to_le_bytes()));
        bytes.extend([0u8; 64]);
        let got = canon_fluorescent(&bytes).expect("found");
        assert!((got[0] - 1522.0 / 1024.0).abs() < 1e-9 && got[1] == 1.0 && (got[2] - 2241.0 / 1024.0).abs() < 1e-9);
        let twice = [bytes.clone(), bytes].concat();
        assert_eq!(canon_fluorescent(&twice), None, "two runs: ambiguous");
        assert_eq!(canon_fluorescent(&[0u8; 200]), None);
    }

    #[test]
    fn no_calibration_outside_camera_raws_range_or_for_an_unknown_body() {
        // (a unit whose preset is a third off the body's: Camera Raw uses none)
        assert_eq!(unit_calibration("Canon EOS R5m2", Some(&canon([1300.0, 1024.0, 1024.0, 1603.0])), || None), None);
        assert_eq!(unit_calibration("Canon EOS R50 V", Some(&canon([1913.0, 1024.0, 1024.0, 1603.0])), || None), None);
        assert_eq!(unit_calibration("Canon EOS R5m2", None, || None), None);
        // (a Canon body's presets have no D65 pair, a Fujifilm body's no 5200 K point)
        assert_eq!(unit_calibration("X-T30 II", Some(&canon([1913.0, 1024.0, 1024.0, 1603.0])), || None), None);
    }

    /// A DNG of a product named with its camera model in brackets finds that profile, v2 first; another make's does not.
    #[test]
    fn a_profile_named_with_the_model_in_brackets_is_found() {
        let listing: std::collections::HashMap<String, std::path::PathBuf> = [
            "dji air 2s (fc3411) adobe standard.dcp",
            "dji mini 2 (fc7303) adobe standard.dcp",
            "dji mini 2 (fc7303) adobe standard v2.dcp",
            "leica q (typ 116) adobe standard.dcp",
        ]
        .into_iter()
        .map(|n| (n.to_string(), std::path::PathBuf::from(n)))
        .collect();
        let found = |make, model| bracketed_profile(&listing, make, model).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(found(Some("DJI"), "FC3411").as_deref(), Some("dji air 2s (fc3411) adobe standard.dcp"));
        assert_eq!(found(Some("DJI"), "FC7303").as_deref(), Some("dji mini 2 (fc7303) adobe standard v2.dcp"));
        assert_eq!(found(Some("Hasselblad"), "FC3411"), None, "another make");
        assert_eq!(found(Some("DJI"), "FC9999"), None);
        assert_eq!(found(Some("DJI"), ""), None);
    }
}
