// Software raytracer in pure AlloyScript (v2 composition).
// Droplet-cluster scene: hero chrome sphere, glossy companions on a
// dark reflective ground, gradient sky. Diffuse + specular + hard
// shadows + one reflective bounce. Vectors are plain [x,y,z] arrays.
// Run (release CLI): alloyscript run examples/graphics/raytrace.as
// Output: examples/output/raytrace.png  (320x180, ~1-2 min)

let W = 320;
let H = 180;

let add = fn(a, b) { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] };
let sub = fn(a, b) { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] };
let scale = fn(a, s) { [a[0] * s, a[1] * s, a[2] * s] };
let dot = fn(a, b) { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] };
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
            [t, n[0], n[1], n[2]]
        }
    }
};

let light_dir = norm([-0.45, 0.8, 0.55]);
let centers = [
    [-0.55, 0.50, 0.2],
    [0.95, 0.05, -0.7],
    [0.30, -0.13, 0.75],
    [-1.35, -0.13, -1.6],
    [1.45, -0.25, -2.0]
];
let radii = [1.05, 0.6, 0.42, 0.42, 0.3];
let cols = [
    [0.62, 0.72, 0.85],
    [0.10, 0.75, 0.72],
    [0.88, 0.22, 0.24],
    [0.55, 0.58, 0.66],
    [0.85, 0.65, 0.25]
];
let refls = [0.65, 0.25, 0.18, 0.55, 0.35];
let specs = [1.2, 0.7, 0.6, 0.8, 0.7];
let powers = [90.0, 40.0, 50.0, 60.0, 40.0];

let trace = fn(ro, rd, depth) {
    let best_t = -1.0;
    let best_n = [0.0, 1.0, 0.0];
    let albedo = [0.0, 0.0, 0.0];
    let refl = 0.0;
    let spec_str = 0.5;
    let spec_pow = 24.0;

    let i = 0;
    while (i < len(centers)) {
        let h = sphere_hit(ro, rd, centers[i], radii[i]);
        if (h[0] > 0.001 && (best_t < 0.0 || h[0] < best_t)) {
            best_t = h[0];
            best_n = [h[1], h[2], h[3]];
            albedo = cols[i];
            refl = refls[i];
            spec_str = specs[i];
            spec_pow = powers[i];
        }
        i = i + 1;
    }
    if (rd[1] < -0.0001) {
        let t = (-0.55 - ro[1]) / rd[1];
        if (t > 0.001 && (best_t < 0.0 || t < best_t)) {
            best_t = t;
            best_n = [0.0, 1.0, 0.0];
            let p = add(ro, scale(rd, t));
            let cx = floor(p[0] * 1.0);
            let cz = floor(p[2] * 1.0);
            if ((cx + cz) % 2 == 0) {
                albedo = [0.30, 0.32, 0.38];
            } else {
                albedo = [0.13, 0.15, 0.20];
            }
            refl = 0.05;
            spec_str = 0.15;
            spec_pow = 18.0;
        }
    }

    if (best_t < 0.0) {
        let t = (rd[1] + 1.0) * 0.5;
        return [
            0.98 + (0.22 - 0.98) * t,
            0.62 + (0.38 - 0.62) * t,
            0.38 + (0.72 - 0.38) * t
        ];
    }

    let p = add(ro, scale(rd, best_t));
    let n = best_n;
    let shadow_ro = add(p, scale(n, 0.002));
    let blocked = false;
    let j = 0;
    while (j < len(centers)) {
        if (sphere_hit(shadow_ro, light_dir, centers[j], radii[j])[0] > 0.001) {
            blocked = true;
        }
        j = j + 1;
    }
    let diff = max(dot(n, light_dir), 0.0);
    let shade = if (blocked) { 0.22 } else { diff };
    let refl_dir = reflect(rd, n);
    let spec = if (blocked) {
        0.0
    } else {
        pow(max(dot(refl_dir, light_dir), 0.0), spec_pow) * spec_str
    };
    let amb = 0.18;
    let col = [
        albedo[0] * (amb + (1.0 - amb) * shade) + spec,
        albedo[1] * (amb + (1.0 - amb) * shade) + spec,
        albedo[2] * (amb + (1.0 - amb) * shade) + spec
    ];
    if (depth > 0 && refl > 0.0) {
        let rc = trace(add(p, scale(n, 0.002)), refl_dir, depth - 1);
        return [
            col[0] * (1.0 - refl) + rc[0] * refl,
            col[1] * (1.0 - refl) + rc[1] * refl,
            col[2] * (1.0 - refl) + rc[2] * refl
        ];
    }
    col
};

let c = canvas(W, H);
let ro = [0.0, 1.0, 4.6];
let iy = 0;
while (iy < H) {
    let ix = 0;
    while (ix < W) {
        let u = (ix + 0.5) * 1.0 / W;
        let v = (iy + 0.5) * 1.0 / H;
        let rd = norm([(u * 2.0 - 1.0) * 0.92, (1.0 - v * 2.0) * 0.52, -1.0]);
        let col = trace(ro, rd, 2);
        px(c, ix, iy, [col[0] * 255.0, col[1] * 255.0, col[2] * 255.0]);
        ix = ix + 1;
    }
    iy = iy + 1;
}
save_png(c, "examples/output/raytrace.png");
print("saved examples/output/raytrace.png");
