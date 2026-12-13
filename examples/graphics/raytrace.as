// Software raytracer in pure AlloyScript — realistic-ish shading from
// vec math alone: diffuse + Blinn-style specular, hard shadows,
// one reflective bounce, checkerboard floor, gradient sky.
// Run: alloyscript run examples/graphics/raytrace.as
// Output: examples/output/raytrace.png  (192x108, ~10-40s in release)

let W = 192;
let H = 108;

// Record-based vec3 (x/y/z fields double as r/g/b for colors).
let vec = fn(x, y, z) { {x: x, y: y, z: z} };
let add = fn(a, b) { vec(a.x + b.x, a.y + b.y, a.z + b.z) };
let sub = fn(a, b) { vec(a.x - b.x, a.y - b.y, a.z - b.z) };
let scale = fn(a, s) { vec(a.x * s, a.y * s, a.z * s) };
let dot = fn(a, b) { a.x * b.x + a.y * b.y + a.z * b.z };
let vlen = fn(a) { sqrt(dot(a, a)) };
let norm = fn(a) { scale(a, 1.0 / vlen(a)) };
let reflect = fn(d, n) { sub(d, scale(n, 2.0 * dot(d, n))) };

let sphere_hit = fn(ro, rd, c, r) {
    let oc = sub(ro, c);
    let b = dot(oc, rd);
    let cc = dot(oc, oc) - r * r;
    let disc = b * b - cc;
    if (disc < 0.0) {
        [-1.0, 0.0, 0.0, 0.0]
    } else {
        let t = -b - sqrt(disc);
        if (t < 0.001) {
            [-1.0, 0.0, 0.0, 0.0]
        } else {
            let p = add(ro, scale(rd, t));
            let n = norm(sub(p, c));
            [t, n.x, n.y, n.z]
        }
    }
};

let light_dir = norm(vec(-0.55, 0.75, 0.45));
let sa_c = vec(-0.9, 0.55, -0.5);
let sa_r = 0.62;
let sb_c = vec(0.95, 0.35, -1.4);
let sb_r = 0.42;
let sc_c = vec(0.15, 1.5, -2.4);
let sc_r = 0.85;

let trace = fn(ro, rd, depth) {
    let best_t = -1.0;
    let best_n = vec(0.0, 1.0, 0.0);
    let albedo = [0.0, 0.0, 0.0];
    let refl = 0.0;

    let ha = sphere_hit(ro, rd, sa_c, sa_r);
    if (ha[0] > 0.001 && (best_t < 0.0 || ha[0] < best_t)) {
        best_t = ha[0];
        best_n = vec(ha[1], ha[2], ha[3]);
        albedo = [0.85, 0.25, 0.30];
        refl = 0.12;
    }
    let hb = sphere_hit(ro, rd, sb_c, sb_r);
    if (hb[0] > 0.001 && (best_t < 0.0 || hb[0] < best_t)) {
        best_t = hb[0];
        best_n = vec(hb[1], hb[2], hb[3]);
        albedo = [0.15, 0.75, 0.70];
        refl = 0.12;
    }
    let hc = sphere_hit(ro, rd, sc_c, sc_r);
    if (hc[0] > 0.001 && (best_t < 0.0 || hc[0] < best_t)) {
        best_t = hc[0];
        best_n = vec(hc[1], hc[2], hc[3]);
        albedo = [0.78, 0.82, 0.88];
        refl = 0.85;
    }
    if (rd.y < -0.0001) {
        let t = (-0.9 - ro.y) / rd.y;
        if (t > 0.001 && (best_t < 0.0 || t < best_t)) {
            best_t = t;
            best_n = vec(0.0, 1.0, 0.0);
            let p = add(ro, scale(rd, t));
            let cx = floor(p.x * 2.0);
            let cz = floor(p.z * 2.0);
            if ((cx + cz) % 2 == 0) {
                albedo = [0.82, 0.84, 0.88];
            } else {
                albedo = [0.16, 0.18, 0.24];
            }
            refl = 0.05;
        }
    }

    if (best_t < 0.0) {
        // sky: horizon warmth -> zenith blue
        let t = (rd.y + 1.0) * 0.5;
        return vec(
            0.98 + (0.22 - 0.98) * t,
            0.62 + (0.38 - 0.62) * t,
            0.38 + (0.72 - 0.38) * t
        );
    }

    let p = add(ro, scale(rd, best_t));
    let n = best_n;
    let shadow_ro = add(p, scale(n, 0.002));
    let blocked = sphere_hit(shadow_ro, light_dir, sa_c, sa_r)[0] > 0.001
        || sphere_hit(shadow_ro, light_dir, sb_c, sb_r)[0] > 0.001
        || sphere_hit(shadow_ro, light_dir, sc_c, sc_r)[0] > 0.001;
    let diff = max(dot(n, light_dir), 0.0);
    let shade = if (blocked) { 0.22 } else { diff };
    let refl_dir = reflect(rd, n);
    let spec = if (blocked) {
        0.0
    } else {
        pow(max(dot(refl_dir, light_dir), 0.0), 40.0) * 0.6
    };
    let amb = 0.18;
    let col = vec(
        albedo[0] * (amb + (1.0 - amb) * shade) + spec,
        albedo[1] * (amb + (1.0 - amb) * shade) + spec,
        albedo[2] * (amb + (1.0 - amb) * shade) + spec
    );
    if (depth > 0 && refl > 0.0) {
        let rc = trace(add(p, scale(n, 0.002)), refl_dir, depth - 1);
        col = vec(
            col.x * (1.0 - refl) + rc.x * refl,
            col.y * (1.0 - refl) + rc.y * refl,
            col.z * (1.0 - refl) + rc.z * refl
        );
    }
    col
};

let c = canvas(W, H);
let ro = vec(0.0, 1.1, 4.2);
let iy = 0;
while (iy < H) {
    let ix = 0;
    while (ix < W) {
        let u = (ix + 0.5) * 1.0 / W;
        let v = (iy + 0.5) * 1.0 / H;
        let rd = norm(vec((u * 2.0 - 1.0) * 1.35, (1.0 - v * 2.0) * 0.76, -1.0));
        let col = trace(ro, rd, 2);
        px(c, ix, iy, [col.x * 255.0, col.y * 255.0, col.z * 255.0]);
        ix = ix + 1;
    }
    iy = iy + 1;
}
save_png(c, "examples/output/raytrace.png");
print("saved examples/output/raytrace.png");
