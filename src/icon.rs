//! Deterministic procedural renderer for the KeyGuard shield+keyboard emblem.

/// Returns the 32x32 straight RGBA window icon bytes alongside `(width, height)`.
pub fn window_icon_rgba() -> (Vec<u8>, u32, u32) {
    let size = 32;
    (render_icon_rgba(size), size, size)
}

/// Deterministically renders a square `size x size` straight RGBA KeyGuard emblem
/// (blue-to-teal protective shield with clean white keycap glyph).
pub fn render_icon_rgba(size: u32) -> Vec<u8> {
    assert!(size > 0, "icon size must be positive");
    let shield_poly = build_shield_polygon();
    let mut out = vec![0u8; (size * size * 4) as usize];

    // 4x4 stratified supersampling per pixel for crisp anti-aliased edges at every size.
    const SAMPLES: usize = 4;
    const INV_SAMPLES: f32 = 1.0 / (SAMPLES as f32);
    const TOTAL_SAMPLES: f32 = (SAMPLES * SAMPLES) as f32;

    let size_f = size as f32;
    let aa_width = (0.55 / size_f).max(0.004);

    for py in 0..size {
        for px in 0..size {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            for sy in 0..SAMPLES {
                let fy = (py as f32 + (sy as f32 + 0.5) * INV_SAMPLES) / size_f;
                let y = fy * 2.0 - 1.0;

                for sx in 0..SAMPLES {
                    let fx = (px as f32 + (sx as f32 + 0.5) * INV_SAMPLES) / size_f;
                    let x = fx * 2.0 - 1.0;

                    let (r, g, b, a) = sample_emblem(x, y, &shield_poly, aa_width);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            let out_a = (acc_a / TOTAL_SAMPLES).clamp(0.0, 1.0);
            let (out_r, out_g, out_b) = if acc_a > 1e-6 {
                (
                    (acc_r / acc_a).clamp(0.0, 1.0),
                    (acc_g / acc_a).clamp(0.0, 1.0),
                    (acc_b / acc_a).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };

            let idx = ((py * size + px) * 4) as usize;
            out[idx] = to_u8(out_r);
            out[idx + 1] = to_u8(out_g);
            out[idx + 2] = to_u8(out_b);
            out[idx + 3] = to_u8(out_a);
        }
    }

    out
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn build_shield_polygon() -> Vec<(f32, f32)> {
    let mut verts = Vec::with_capacity(40);

    // Top convex crest from left shoulder (-0.68, -0.68) through peak (0.0, -0.82) to right shoulder.
    const TOP_STEPS: usize = 12;
    for i in 0..=TOP_STEPS {
        let t = (i as f32) / (TOP_STEPS as f32);
        let x = -0.68 + 1.36 * t;
        let norm_x = x / 0.68;
        let y = -0.82 + 0.14 * norm_x * norm_x;
        verts.push((x, y));
    }

    // Right lower smooth cubic Bezier from (0.64, 0.02) down to bottom tip (0.0, 0.82).
    const SIDE_STEPS: usize = 12;
    let p0 = (0.64f32, 0.02f32);
    let p1 = (0.62f32, 0.42f32);
    let p2 = (0.28f32, 0.68f32);
    let p3 = (0.0f32, 0.82f32);

    for i in 0..=SIDE_STEPS {
        let t = (i as f32) / (SIDE_STEPS as f32);
        verts.push(cubic_bezier(p0, p1, p2, p3, t));
    }

    // Left lower smooth cubic Bezier mirrored back up to (-0.64, 0.02).
    for i in 1..=SIDE_STEPS {
        let t = 1.0 - (i as f32) / (SIDE_STEPS as f32);
        let (x, y) = cubic_bezier(p0, p1, p2, p3, t);
        verts.push((-x, y));
    }

    verts
}

fn cubic_bezier(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    p3: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    let x = uuu * p0.0 + 3.0 * uu * t * p1.0 + 3.0 * u * tt * p2.0 + ttt * p3.0;
    let y = uuu * p0.1 + 3.0 * uu * t * p1.1 + 3.0 * u * tt * p2.1 + ttt * p3.1;
    (x, y)
}

fn sd_polygon(px: f32, py: f32, verts: &[(f32, f32)]) -> f32 {
    let n = verts.len();
    let mut min_dist_sq = f32::INFINITY;
    let mut inside = false;

    for i in 0..n {
        let (ax, ay) = verts[i];
        let (bx, by) = verts[(i + 1) % n];

        let ex = bx - ax;
        let ey = by - ay;
        let wx = px - ax;
        let wy = py - ay;
        let denom = ex * ex + ey * ey;
        let t = if denom > 0.0 {
            ((wx * ex + wy * ey) / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = wx - ex * t;
        let dy = wy - ey * t;
        let d2 = dx * dx + dy * dy;
        if d2 < min_dist_sq {
            min_dist_sq = d2;
        }

        if (ay > py) != (by > py) {
            let intersect_x = ax + (py - ay) * (bx - ax) / (by - ay);
            if px < intersect_x {
                inside = !inside;
            }
        }
    }

    let dist = min_dist_sq.sqrt();
    if inside { -dist } else { dist }
}

fn sd_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn sd_keycaps(px: f32, py: f32) -> f32 {
    // Top row: three crisp square keycaps.
    let k1 = sd_rounded_box(px, py, -0.34, -0.24, 0.115, 0.115, 0.042);
    let k2 = sd_rounded_box(px, py, 0.0, -0.24, 0.115, 0.115, 0.042);
    let k3 = sd_rounded_box(px, py, 0.34, -0.24, 0.115, 0.115, 0.042);

    // Bottom row: wide spacebar keycap.
    let spacebar = sd_rounded_box(px, py, 0.0, 0.10, 0.42, 0.105, 0.042);

    k1.min(k2).min(k3).min(spacebar)
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rgb(c0: (f32, f32, f32), c1: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    (lerp(c0.0, c1.0, t), lerp(c0.1, c1.1, t), lerp(c0.2, c1.2, t))
}

fn blend_over(base: (f32, f32, f32), top: (f32, f32, f32), alpha: f32) -> (f32, f32, f32) {
    lerp_rgb(base, top, alpha.clamp(0.0, 1.0))
}

fn sample_emblem(x: f32, y: f32, shield_poly: &[(f32, f32)], aa: f32) -> (f32, f32, f32, f32) {
    // Round the shield corners slightly for a clean modern silhouette.
    let d_shield = sd_polygon(x, y, shield_poly) - 0.06;
    let shield_alpha = 1.0 - smoothstep(-aa, aa, d_shield);
    if shield_alpha <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Blue-to-teal diagonal gradient across the shield body.
    let grad_t = (((y + 0.88) / 1.76) * 0.72 + ((x + 0.74) / 1.48) * 0.28).clamp(0.0, 1.0);
    let top_blue = (0.106, 0.451, 0.910); // #1B73E8
    let mid_cyan = (0.055, 0.596, 0.831); // #0E98D4
    let bot_teal = (0.051, 0.580, 0.533); // #0D9488

    let mut color = if grad_t < 0.5 {
        lerp_rgb(top_blue, mid_cyan, grad_t * 2.0)
    } else {
        lerp_rgb(mid_cyan, bot_teal, (grad_t - 0.5) * 2.0)
    };

    // Subtle right-half heraldic facet for clean 3D depth.
    let facet = smoothstep(-aa, aa, x) * 0.11;
    color = blend_over(color, (0.025, 0.165, 0.290), facet);

    // Subtle upper specular highlight.
    let gloss = (1.0 - smoothstep(-0.85, 0.05, y)) * 0.12;
    color = blend_over(color, (0.78, 0.94, 1.0), gloss);

    // Crisp inner rim highlight just inside the outer border.
    let inner_rim = smoothstep(-0.105, -0.075, d_shield) * (1.0 - smoothstep(-0.055, -0.035, d_shield));
    color = blend_over(color, (0.62, 0.92, 1.0), inner_rim * 0.38);

    // Dark navy outer border so the shield stays sharp on both Light and Dark taskbars.
    let border = smoothstep(-0.048, -0.032, d_shield);
    color = blend_over(color, (0.039, 0.212, 0.361), border * 0.92);

    // Subtle drop shadow directly below the keycaps for tactile contrast.
    let d_shadow = sd_keycaps(x, y - 0.045);
    let shadow_alpha = (1.0 - smoothstep(-aa * 2.0, aa * 2.5, d_shadow)) * 0.34;
    color = blend_over(color, (0.020, 0.125, 0.225), shadow_alpha);

    // Clean white keycap glyph (with subtle cool-ice lower bevel for sculpted keycap depth).
    let d_keys = sd_keycaps(x, y);
    let key_alpha = 1.0 - smoothstep(-aa, aa, d_keys);
    if key_alpha > 0.0 {
        let bevel_t = smoothstep(-0.02, 0.05, sd_keycaps(x, y + 0.035));
        let key_color = lerp_rgb((1.0, 1.0, 1.0), (0.86, 0.94, 0.99), bevel_t * 0.65);
        color = blend_over(color, key_color, key_alpha);
    }

    (color.0, color.1, color.2, shield_alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_window_icon_rgba_has_expected_dimensions_and_non_empty_pixels() {
        let (bytes, w, h) = window_icon_rgba();
        assert_eq!((w, h), (32, 32));
        assert_eq!(bytes.len(), (w * h * 4) as usize);
        assert!(bytes.chunks_exact(4).any(|px| px[3] > 0));
    }

    #[test]
    fn test_embedded_manifest_requires_administrator() {
        let manifest = include_str!("../assets/keyguard.manifest");
        assert!(manifest.contains(r#"level="requireAdministrator""#));
        assert!(manifest.contains("PerMonitorV2"));
        assert!(manifest.contains("Microsoft.Windows.Common-Controls"));
        assert!(manifest.contains(r#"version="6.0.0.0""#));
    }

    #[test]
    fn test_keyguard_ico_contains_valid_multi_resolution_entries() {
        let ico = include_bytes!("../assets/keyguard.ico");
        assert!(ico.len() > 6 + 4 * 16, "ICO file too small");

        // ICONDIR header: reserved=0, type=1 (ICO), count=4
        assert_eq!(u16::from_le_bytes([ico[0], ico[1]]), 0);
        assert_eq!(u16::from_le_bytes([ico[2], ico[3]]), 1);
        let count = u16::from_le_bytes([ico[4], ico[5]]);
        assert_eq!(count, 4);

        let expected_dims = [(16u8, 16u8), (32, 32), (48, 48), (0, 0)];
        for (i, &(exp_w, exp_h)) in expected_dims.iter().enumerate() {
            let base = 6 + i * 16;
            let w = ico[base];
            let h = ico[base + 1];
            let bit_count = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
            let byte_len =
                u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                    as usize;
            let offset = u32::from_le_bytes([
                ico[base + 12],
                ico[base + 13],
                ico[base + 14],
                ico[base + 15],
            ]) as usize;

            assert_eq!((w, h), (exp_w, exp_h));
            assert_eq!(bit_count, 32);
            assert!(byte_len > 0);
            assert!(offset + byte_len <= ico.len());

            let payload = &ico[offset..offset + byte_len];
            if (exp_w, exp_h) == (0, 0) {
                // 256x256 entry stored as PNG-in-ICO
                assert_eq!(&payload[..8], b"\x89PNG\r\n\x1a\n");
            } else {
                // 16/32/48 entries stored as 32bpp BITMAPINFOHEADER DIB
                let header_size =
                    u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                assert_eq!(header_size, 40);

                // Verify the 32x32 DIB entry matches `window_icon_rgba()` pixel-for-pixel.
                if (exp_w, exp_h) == (32, 32) {
                    let (rgba, w32, h32) = window_icon_rgba();
                    let dib_pixels = &payload[40..40 + (w32 * h32 * 4) as usize];
                    for y in 0..h32 {
                        let dib_row = ((h32 - 1 - y) * w32 * 4) as usize;
                        let rgba_row = (y * w32 * 4) as usize;
                        for x in 0..w32 as usize {
                            let d = dib_row + x * 4;
                            let r = rgba_row + x * 4;
                            assert_eq!(
                                [dib_pixels[d + 2], dib_pixels[d + 1], dib_pixels[d], dib_pixels[d + 3]],
                                [rgba[r], rgba[r + 1], rgba[r + 2], rgba[r + 3]],
                                "32x32 ICO pixel mismatch at ({x}, {y})"
                            );
                        }
                    }
                }
            }
        }
    }
}
