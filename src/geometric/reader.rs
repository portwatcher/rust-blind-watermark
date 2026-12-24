//! Locate the canvas in an edited image and decode it.

use super::{
    carrier::{band, canonical_size, Carrier, HIGH},
    code,
    plane::{Front, Plane},
    polish::polish,
    search,
    view::{Map, View},
    Frame, CLASSES,
};
use crate::{prng, ImageBufferRef};

/// Maps to refine for each kind of search.
const MAPS: usize = 3;
/// Pilot evidence that justifies a decoding attempt, and further attempts
/// with other weights. Random maps stay near 5.
const PLAUSIBLE: f32 = 5.5;
const CERTAIN: f32 = 8.0;
/// Upper band limits and noise estimates to try. Each one suits other edits.
const FRONTS: [(f32, Front); 4] = [
    (HIGH, Front::FIRST),
    (
        HIGH,
        Front {
            radius: 2.0,
            floor: 1.0,
        },
    ),
    (0.18, Front::FIRST),
    (
        HIGH,
        Front {
            radius: 3.0,
            floor: 0.4,
        },
    ),
];

fn view(image: ImageBufferRef<'_>) -> View {
    let (w, h) = canonical_size(image.width as usize, image.height as usize);
    View::new(&Plane::read(image, w, h))
}

fn decode(
    canvas: Vec<f32>,
    band: &[f32],
    carrier: &Carrier,
    schedule: &prng::KeySchedule,
) -> Option<Vec<u8>> {
    let filtered = carrier.matched(band, canvas);
    CLASSES.into_iter().find_map(|class| {
        let soft = carrier.collect(&filtered, Frame::coded_len(class));
        Frame::open(&code::decode(&soft), schedule)
    })
}

/// Read an image that has the size and position of the original.
pub(super) fn unedited(
    image: ImageBufferRef<'_>,
    carrier: &Carrier,
    schedule: &prng::KeySchedule,
) -> Option<Vec<u8>> {
    let canvas = view(image).rectify(&Map::scale(1.0, 1.0))?.canvas;
    decode(canvas, &band(HIGH), carrier, schedule)
}

pub(super) fn extract(
    image: ImageBufferRef<'_>,
    schedule: &prng::KeySchedule,
    threads: usize,
) -> Option<Vec<u8>> {
    let carrier = Carrier::new(schedule);
    let view = view(image);
    let maps = search::locate(&view, &carrier);
    attempt(&view, &carrier, schedule, maps, false).or_else(|| {
        // The search with perspective takes longer. Start with the weakest.
        (0..=search::RINGS).find_map(|ring| {
            let maps = search::locate_tilted(&view, &carrier, ring, threads);
            attempt(&view, &carrier, schedule, maps, true)
        })
    })
}

fn attempt(
    view: &View,
    carrier: &Carrier,
    schedule: &prng::KeySchedule,
    maps: Vec<Map>,
    projective: bool,
) -> Option<Vec<u8>> {
    maps.into_iter().take(MAPS).find_map(|map| {
        let coarser = view.matched_scale(&map);
        let (view, map) = coarser.as_ref().map_or((view, map), |(v, m)| (v, *m));
        let area = projective.then(|| search::middle(view));
        let (evidence, map, rectified) = polish(view, carrier, map, area)?;
        if evidence < PLAUSIBLE {
            return None;
        }
        let mut first = Some(rectified);
        let count = if evidence < CERTAIN { 1 } else { FRONTS.len() };
        FRONTS[..count].iter().find_map(|&(high, front)| {
            let canvas = match first.take() {
                Some(r) => r.canvas,
                None => view.reweighted(front).rectify(&map)?.canvas,
            };
            decode(canvas, &band(high), carrier, schedule)
        })
    })
}
