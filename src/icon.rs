//! Shared by the window, tray and Windows executable resources.
pub const ACCENT: [u8; 3] = [110, 106, 224];
pub const ONLINE: [u8; 3] = [76, 183, 130];
pub const DEGRADED: [u8; 3] = [226, 179, 64];
pub const OFFLINE: [u8; 3] = [229, 72, 77];
pub const CHECKING: [u8; 3] = [110, 114, 123];

pub fn pixels(size: u32, status: Option<[u8; 3]>) -> Vec<u8> {
    let n = size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let radius = n * 0.24;
    let seg = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let qx = (px - n / 2.).abs() - (n / 2. - radius);
            let qy = (py - n / 2.).abs() - (n / 2. - radius);
            let outside =
                (qx.max(0.).powi(2) + qy.max(0.).powi(2)).sqrt() + qx.max(qy).min(0.) - radius;
            let cover = (0.5 - outside).clamp(0., 1.);
            let mut c = ACCENT.map(f32::from);
            let w = n * 0.085;
            let pts = [
                (0.24, 0.34),
                (0.37, 0.70),
                (0.5, 0.42),
                (0.63, 0.70),
                (0.76, 0.34),
            ];
            let d = pts
                .windows(2)
                .map(|p| seg(px, py, p[0].0 * n, p[0].1 * n, p[1].0 * n, p[1].1 * n))
                .fold(f32::MAX, f32::min);
            let ink = (w / 2. + 0.5 - d).clamp(0., 1.);
            for ch in &mut c {
                *ch = *ch * (1. - ink) + 255. * ink;
            }
            let mut alpha = cover;
            if let Some(s) = status {
                let (cx, cy, r) = (n * 0.8, n * 0.8, n * 0.2);
                let dd = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let ring = (r + n * 0.06 + 0.5 - dd).clamp(0., 1.);
                let dot = (r + 0.5 - dd).clamp(0., 1.);
                for ch in &mut c {
                    *ch *= 1. - ring;
                }
                alpha = alpha.max(ring);
                let sc = s.map(f32::from);
                for (ch, v) in c.iter_mut().zip(sc) {
                    *ch = *ch * (1. - dot) + v * dot;
                }
            }
            out.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, (alpha * 255.) as u8]);
        }
    }
    out
}
