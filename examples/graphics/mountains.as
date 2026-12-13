// Atmospheric layered mountains — procedural ridges + haze + grain.
// Matches the reference photo's structure: cool dawn sky, sun glow,
// five receding ridges dissolving into mist, dark foreground.
// Run: alloyscript run examples/graphics/mountains.as

let W = 640;
let H = 360;
let c = canvas(W, H);

// dawn sky: pale zenith -> warm misty horizon
gradient_rect(c, 0, 0, W, 210, [140, 176, 220], [240, 230, 206]);

// sun glow (radial, edge fades into sky via alpha)
gradient_circle_fill(c, 516, 62, 78, [255, 244, 205], [255, 214, 150, 0]);
circle_fill(c, 516, 62, 17, [255, 248, 220]);

// wispy clouds: layered translucent ellipses
ellipse_fill(c, 150, 62, 90, 15, [255, 255, 255, 46]);
ellipse_fill(c, 190, 54, 64, 11, [255, 255, 255, 60]);
ellipse_fill(c, 420, 96, 110, 13, [255, 255, 255, 40]);
ellipse_fill(c, 452, 88, 70, 9, [255, 255, 255, 55]);
ellipse_fill(c, 90, 120, 80, 10, [255, 255, 255, 34]);

// procedural ridge: sine-sum skyline, filled to the bottom edge
let ridge = fn(base, amp, seed, color) {
    let pts = [];
    let x = -12;
    while (x <= W + 12) {
        let y = base + sin(x * 0.012 + seed) * amp
            + sin(x * 0.037 + seed * 2.7) * amp * 0.45
            + sin(x * 0.11 + seed * 5.0) * amp * 0.16;
        pts = pts + [[x, y]];
        x = x + 8;
    }
    pts = pts + [[W + 12, H], [-12, H]];
    polygon_fill(c, pts, color);
};

// back-to-front, alpha decreasing with distance = aerial perspective
ridge(150, 24, 1.7, [122, 152, 192, 185]);
rect_fill(c, 0, 118, W, 86, [233, 238, 244, 42]);
ridge(196, 30, 4.2, [92, 118, 166, 208]);
rect_fill(c, 0, 160, W, 70, [230, 236, 244, 30]);
ridge(240, 28, 8.9, [58, 84, 128, 232]);
ridge(288, 24, 13.3, [34, 52, 92, 248]);
ridge(326, 20, 19.1, [16, 26, 52, 255]);

// film grain: deterministic hash speckle (breaks the flat CG look)
let gy = 0;
while (gy < H) {
    let gx = 0;
    while (gx < W) {
        let n = sin(gx * 12.9898 + gy * 78.233) * 43758.5453;
        let f = n - floor(n);
        if (f > 0.93) {
            px(c, gx, gy, [255, 255, 255, 26]);
        } else {
            if (f < 0.06) {
                px(c, gx, gy, [0, 0, 0, 40]);
            }
        }
        gx = gx + 3;
    }
    gy = gy + 3;
}

// distant birds
line(c, 120, 70, 128, 65, [30, 38, 58, 200]);
line(c, 128, 65, 136, 70, [30, 38, 58, 200]);
line(c, 150, 84, 157, 80, [30, 38, 58, 170]);
line(c, 157, 80, 164, 84, [30, 38, 58, 170]);

save_png(c, "examples/output/mountains.png");
print("saved examples/output/mountains.png");
