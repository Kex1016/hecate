//! Regions of interest in a screenshot, for the region selector's "image under the cursor"
//! guesses. A port of what `find_regions.py` asked of opencv: selective search (Uijlings et
//! al.) in its fast form, then the script's size filters and non-maximum suppression.
//!
//! Selective search: Felzenszwalb graph segmentation in two colour spaces (HSV, Lab) at two
//! values of `k`, then each segmentation is merged greedily by colour, size and fill
//! similarity; every region ever formed contributes its bounding box. opencv's exact
//! similarity weights are not reproduced, so the boxes are close to, not identical with, the
//! old ones.

use std::collections::{BinaryHeap, HashMap};

use image::RgbImage;
use image::imageops::{FilterType, resize};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Region {
    fn area(&self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }
}

#[derive(Debug, Clone)]
pub struct Params {
    pub min_width: i32,
    pub min_height: i32,
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
    pub quality: bool,
    pub k: f32,
    pub min_size: usize,
    pub sigma: f32,
    pub resize_factor: f32,
}

impl Default for Params {
    /// The script's command-line defaults.
    fn default() -> Self {
        Self {
            min_width: 200,
            min_height: 100,
            max_width: None,
            max_height: None,
            quality: false,
            k: 3000.0,
            min_size: 50,
            sigma: 0.6,
            resize_factor: 0.1,
        }
    }
}

pub fn iou(a: &Region, b: &Region) -> f64 {
    let xa = a.x.max(b.x);
    let ya = a.y.max(b.y);
    let xb = (a.x + a.width).min(b.x + b.width);
    let yb = (a.y + a.height).min(b.y + b.height);
    let inter = i64::from((xb - xa).max(0)) * i64::from((yb - ya).max(0));
    let union = a.area() + b.area() - inter;
    if union > 0 {
        inter as f64 / union as f64
    } else {
        0.0
    }
}

/// Largest first; drop what overlaps a kept region by `threshold` or more.
pub fn non_max_suppression(mut regions: Vec<Region>, threshold: f64) -> Vec<Region> {
    regions.sort_by_key(|r| std::cmp::Reverse(r.area()));
    let mut keep: Vec<Region> = Vec::new();
    for r in regions {
        if keep.iter().all(|k| iou(k, &r) < threshold) {
            keep.push(r);
        }
    }
    keep
}

// ---------------------------------------------------------------- colour spaces

#[derive(Clone, Copy)]
enum Space {
    Hsv,
    Lab,
}

/// Three planes scaled to 0..=255.
type Planes = [Vec<f32>; 3];

fn to_planes(img: &RgbImage, space: Space) -> Planes {
    let n = (img.width() * img.height()) as usize;
    let mut out: Planes = [
        Vec::with_capacity(n),
        Vec::with_capacity(n),
        Vec::with_capacity(n),
    ];
    for p in img.pixels() {
        let [r, g, b] = p.0.map(|v| f32::from(v) / 255.0);
        let c = match space {
            Space::Hsv => {
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let d = max - min;
                let h = if d == 0.0 {
                    0.0
                } else if max == r {
                    ((g - b) / d).rem_euclid(6.0)
                } else if max == g {
                    (b - r) / d + 2.0
                } else {
                    (r - g) / d + 4.0
                };
                [
                    h / 6.0 * 255.0,
                    if max == 0.0 { 0.0 } else { d / max * 255.0 },
                    max * 255.0,
                ]
            }
            Space::Lab => {
                let lin = |c: f32| {
                    if c <= 0.04045 {
                        c / 12.92
                    } else {
                        ((c + 0.055) / 1.055).powf(2.4)
                    }
                };
                let (r, g, b) = (lin(r), lin(g), lin(b));
                let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
                let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
                let f = |t: f32| {
                    if t > 0.008856 {
                        t.cbrt()
                    } else {
                        7.787 * t + 16.0 / 116.0
                    }
                };
                let (fx, fy, fz) = (f(x), f(y), f(z));
                [
                    (116.0 * fy - 16.0) * 255.0 / 100.0,
                    (500.0 * (fx - fy) + 128.0).clamp(0.0, 255.0),
                    (200.0 * (fy - fz) + 128.0).clamp(0.0, 255.0),
                ]
            }
        };
        for i in 0..3 {
            out[i].push(c[i].clamp(0.0, 255.0));
        }
    }
    out
}

fn gaussian_blur(plane: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return plane.to_vec();
    }
    let radius = (sigma * 4.0).ceil().max(1.0) as isize;
    let mut kernel: Vec<f32> = (-radius..=radius)
        .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);

    let clamp = |v: isize, max: usize| v.clamp(0, max as isize - 1) as usize;
    let mut tmp = vec![0.0; plane.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (i, k) in kernel.iter().enumerate() {
                acc += k * plane[y * w + clamp(x as isize + i as isize - radius, w)];
            }
            tmp[y * w + x] = acc;
        }
    }
    let mut out = vec![0.0; plane.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (i, k) in kernel.iter().enumerate() {
                acc += k * tmp[clamp(y as isize + i as isize - radius, h) * w + x];
            }
            out[y * w + x] = acc;
        }
    }
    out
}

// ---------------------------------------------------------------- segmentation

struct Dsu {
    parent: Vec<u32>,
    size: Vec<u32>,
    thresh: Vec<f32>,
}

impl Dsu {
    fn new(n: usize, k: f32) -> Self {
        Self {
            parent: (0..n as u32).collect(),
            size: vec![1; n],
            thresh: vec![k; n],
        }
    }
    fn find(&mut self, mut a: u32) -> u32 {
        while self.parent[a as usize] != a {
            self.parent[a as usize] = self.parent[self.parent[a as usize] as usize];
            a = self.parent[a as usize];
        }
        a
    }
    fn union(&mut self, a: u32, b: u32) -> u32 {
        let (big, small) = if self.size[a as usize] >= self.size[b as usize] {
            (a, b)
        } else {
            (b, a)
        };
        self.parent[small as usize] = big;
        self.size[big as usize] += self.size[small as usize];
        big
    }
}

/// Felzenszwalb and Huttenlocher's graph segmentation (8-connected); returns a label per
/// pixel, numbered from 0.
fn segment(planes: &Planes, w: usize, h: usize, k: f32, sigma: f32, min_size: usize) -> (Vec<u32>, usize) {
    let smooth: Vec<Vec<f32>> = planes.iter().map(|p| gaussian_blur(p, w, h, sigma)).collect();
    let weight =
        |a: usize, b: usize| -> f32 { smooth.iter().map(|p| (p[a] - p[b]).powi(2)).sum::<f32>().sqrt() };
    let mut edges: Vec<(f32, u32, u32)> = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let a = y * w + x;
            for (dx, dy) in [(1isize, 0isize), (0, 1), (1, 1), (1, -1)] {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                    continue;
                }
                let b = ny as usize * w + nx as usize;
                edges.push((weight(a, b), a as u32, b as u32));
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut dsu = Dsu::new(w * h, k);
    for &(wt, a, b) in &edges {
        let (a, b) = (dsu.find(a), dsu.find(b));
        if a != b && wt <= dsu.thresh[a as usize] && wt <= dsu.thresh[b as usize] {
            let root = dsu.union(a, b);
            dsu.thresh[root as usize] = wt + k / dsu.size[root as usize] as f32;
        }
    }
    for &(_, a, b) in &edges {
        let (a, b) = (dsu.find(a), dsu.find(b));
        if a != b
            && ((dsu.size[a as usize] as usize) < min_size || (dsu.size[b as usize] as usize) < min_size)
        {
            dsu.union(a, b);
        }
    }
    let mut ids: HashMap<u32, u32> = HashMap::new();
    let labels: Vec<u32> = (0..w * h)
        .map(|i| {
            let root = dsu.find(i as u32);
            let next = ids.len() as u32;
            *ids.entry(root).or_insert(next)
        })
        .collect();
    (labels, ids.len())
}

// ---------------------------------------------------------------- grouping

const BINS: usize = 25;

#[derive(Clone)]
struct Node {
    hist: [[f32; BINS]; 3],
    size: f32,
    min: (i32, i32),
    max: (i32, i32),
    alive: bool,
}

fn similarity(a: &Node, b: &Node, image_size: f32) -> f32 {
    let colour: f32 = (0..3)
        .map(|c| (0..BINS).map(|i| a.hist[c][i].min(b.hist[c][i])).sum::<f32>())
        .sum::<f32>()
        / 3.0;
    let size = 1.0 - (a.size + b.size) / image_size;
    let bw = (a.max.0.max(b.max.0) - a.min.0.min(b.min.0) + 1) as f32;
    let bh = (a.max.1.max(b.max.1) - a.min.1.min(b.min.1) + 1) as f32;
    let fill = 1.0 - (bw * bh - a.size - b.size) / image_size;
    colour + size + fill
}

struct Candidate {
    sim: f32,
    a: usize,
    b: usize,
}
impl PartialEq for Candidate {
    fn eq(&self, o: &Self) -> bool {
        self.sim == o.sim
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Candidate {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.sim.total_cmp(&o.sim)
    }
}

/// One segmentation merged greedily; pushes every region's box.
fn group(
    planes: &Planes,
    labels: &[u32],
    count: usize,
    w: usize,
    h: usize,
    boxes: &mut Vec<(i32, i32, i32, i32)>,
) {
    let mut nodes: Vec<Node> = (0..count)
        .map(|_| Node {
            hist: [[0.0; BINS]; 3],
            size: 0.0,
            min: (i32::MAX, i32::MAX),
            max: (-1, -1),
            alive: true,
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let n = &mut nodes[labels[i] as usize];
            n.size += 1.0;
            n.min = (n.min.0.min(x as i32), n.min.1.min(y as i32));
            n.max = (n.max.0.max(x as i32), n.max.1.max(y as i32));
            for (hist, plane) in n.hist.iter_mut().zip(planes) {
                hist[((plane[i] / 256.0 * BINS as f32) as usize).min(BINS - 1)] += 1.0;
            }
        }
    }
    for n in &mut nodes {
        for c in 0..3 {
            n.hist[c].iter_mut().for_each(|v| *v /= n.size);
        }
    }
    let mut neighbours = std::collections::HashSet::new();
    for y in 0..h {
        for x in 0..w {
            let a = labels[y * w + x];
            for (dx, dy) in [(1, 0), (0, 1), (1, 1), (-1, 1)] {
                let (nx, ny) = (x as isize + dx, y as isize + dy);
                if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                    continue;
                }
                let b = labels[ny as usize * w + nx as usize];
                if a != b {
                    neighbours.insert((a.min(b) as usize, a.max(b) as usize));
                }
            }
        }
    }
    let image_size = (w * h) as f32;
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut heap = BinaryHeap::new();
    for &(a, b) in &neighbours {
        adj.entry(a).or_default().push(b);
        adj.entry(b).or_default().push(a);
        heap.push(Candidate {
            sim: similarity(&nodes[a], &nodes[b], image_size),
            a,
            b,
        });
    }
    let boxed = |n: &Node| (n.min.0, n.min.1, n.max.0 - n.min.0 + 1, n.max.1 - n.min.1 + 1);
    boxes.extend(nodes.iter().map(boxed));

    while let Some(Candidate { a, b, .. }) = heap.pop() {
        if !nodes[a].alive || !nodes[b].alive {
            continue;
        }
        let (na, nb) = (nodes[a].clone(), nodes[b].clone());
        let size = na.size + nb.size;
        let mut merged = Node {
            hist: [[0.0; BINS]; 3],
            size,
            min: (na.min.0.min(nb.min.0), na.min.1.min(nb.min.1)),
            max: (na.max.0.max(nb.max.0), na.max.1.max(nb.max.1)),
            alive: true,
        };
        for c in 0..3 {
            for i in 0..BINS {
                merged.hist[c][i] = (na.hist[c][i] * na.size + nb.hist[c][i] * nb.size) / size;
            }
        }
        nodes[a].alive = false;
        nodes[b].alive = false;
        let id = nodes.len();
        boxes.push(boxed(&merged));
        let mut around: Vec<usize> = adj
            .remove(&a)
            .into_iter()
            .flatten()
            .chain(adj.remove(&b).into_iter().flatten())
            .collect();
        around.sort_unstable();
        around.dedup();
        around.retain(|&n| n != a && n != b && nodes[n].alive);
        nodes.push(merged);
        for &n in &around {
            let list = adj.entry(n).or_default();
            list.retain(|&x| x != a && x != b);
            list.push(id);
            heap.push(Candidate {
                sim: similarity(&nodes[id], &nodes[n], image_size),
                a: id,
                b: n,
            });
        }
        adj.insert(id, around);
    }
}

/// Selective search over `img`; boxes in `img`'s own pixels.
pub fn selective_search(img: &RgbImage, k: f32, inc_k: f32, sigma: f32, quality: bool) -> Vec<Region> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 2 || h < 2 {
        return Vec::new();
    }
    let spaces = [Space::Hsv, Space::Lab];
    let steps = if quality { 3 } else { 2 };
    let mut boxes = Vec::new();
    for space in spaces {
        let planes = to_planes(img, space);
        for step in 0..steps {
            let (labels, count) = segment(&planes, w, h, k + inc_k * step as f32, sigma, 1);
            group(&planes, &labels, count, w, h, &mut boxes);
        }
    }
    let mut seen = std::collections::HashSet::new();
    boxes
        .into_iter()
        .filter(|b| seen.insert(*b))
        .map(|(x, y, width, height)| Region { x, y, width, height })
        .collect()
}

/// What `find_regions()` of the script did with an already-decoded image.
pub fn find_regions(img: &RgbImage, p: &Params) -> Vec<Region> {
    let (ow, oh) = (img.width() as i32, img.height() as i32);
    let small;
    let work = if (p.resize_factor - 1.0).abs() > f32::EPSILON {
        let nw = ((ow as f32 * p.resize_factor) as u32).max(1);
        let nh = ((oh as f32 * p.resize_factor) as u32).max(1);
        small = resize(img, nw, nh, FilterType::Triangle);
        &small
    } else {
        img
    };
    // The script passes `min_size` as selective search's `inc_k`.
    let rects = selective_search(work, p.k, p.min_size as f32, p.sigma, p.quality);
    let f = p.resize_factor;
    let scale = |v: i32| {
        if (f - 1.0).abs() > f32::EPSILON {
            (v as f32 / f) as i32
        } else {
            v
        }
    };
    let regions: Vec<Region> = rects
        .into_iter()
        .map(|r| Region {
            x: scale(r.x),
            y: scale(r.y),
            width: scale(r.width),
            height: scale(r.height),
        })
        .filter(|r| !(r.width == ow && r.height == oh && r.x == 0 && r.y == 0))
        .filter(|r| r.width > p.min_width && r.height > p.min_height)
        .filter(|r| p.max_width.is_none_or(|m| r.width < m) && p.max_height.is_none_or(|m| r.height < m))
        .collect();
    non_max_suppression(regions, 0.7)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn scene() -> RgbImage {
        // Two flat rectangles on a gradient-free background.
        let mut img = RgbImage::from_pixel(400, 300, Rgb([20, 20, 28]));
        for y in 40..140 {
            for x in 30..230 {
                img.put_pixel(x, y, Rgb([230, 60, 60]));
            }
        }
        for y in 160..280 {
            for x in 250..390 {
                img.put_pixel(x, y, Rgb([60, 200, 90]));
            }
        }
        img
    }

    #[test]
    fn iou_and_nms() {
        let a = Region {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let b = Region {
            x: 10,
            y: 0,
            width: 100,
            height: 100,
        };
        let c = Region {
            x: 300,
            y: 300,
            width: 10,
            height: 10,
        };
        assert!((iou(&a, &a) - 1.0).abs() < 1e-9);
        assert!(iou(&a, &c) == 0.0);
        let kept = non_max_suppression(vec![a, b, c], 0.7);
        assert_eq!(kept, vec![a, c]);
    }

    #[test]
    fn finds_the_rectangles() {
        let p = Params {
            min_width: 50,
            min_height: 50,
            resize_factor: 1.0,
            k: 150.0,
            min_size: 20,
            sigma: 0.8,
            ..Params::default()
        };
        let regions = find_regions(&scene(), &p);
        let near = |r: &Region, x: i32, y: i32, w: i32, h: i32| {
            (r.x - x).abs() <= 4
                && (r.y - y).abs() <= 4
                && (r.width - w).abs() <= 8
                && (r.height - h).abs() <= 8
        };
        assert!(regions.iter().any(|r| near(r, 30, 40, 200, 100)), "{regions:?}");
        assert!(regions.iter().any(|r| near(r, 250, 160, 140, 120)), "{regions:?}");
        assert!(
            regions
                .iter()
                .all(|r| !(r.x == 0 && r.y == 0 && r.width == 400 && r.height == 300))
        );
    }

    #[test]
    fn resizing_and_max_filters_work() {
        let p = Params {
            min_width: 100,
            min_height: 60,
            max_width: Some(300),
            max_height: Some(200),
            resize_factor: 0.5,
            k: 150.0,
            min_size: 20,
            sigma: 0.8,
            ..Params::default()
        };
        let regions = find_regions(&scene(), &p);
        assert!(!regions.is_empty());
        assert!(
            regions
                .iter()
                .all(|r| r.width > 100 && r.width < 300 && r.height > 60 && r.height < 200)
        );
    }

    #[test]
    fn tiny_images_do_not_panic() {
        let img = RgbImage::from_pixel(1, 1, Rgb([1, 2, 3]));
        assert!(find_regions(&img, &Params::default()).is_empty());
    }
}
