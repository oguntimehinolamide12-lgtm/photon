// Pixel art landscape at native resolution (128x80, no scaling tricks).
// Techniques: banded gradient sky + dither rows, hash stars, procedural
// ridge columns, sun glow, lake reflection shimmer, silhouette figure.
// Run: alloyscript run examples/pixel/landscape.as

let W = 128;
let H = 80;
let c = canvas(W, H);

// sky gradient bands with dithered transitions
let y = 0;
while (y < 58) {
    let r = 38 + (238 - 38) * y / 58;
    let g = 48 + (170 - 48) * y / 58;
    let b = 92 + (110 - 92) * y / 58;
    rect_fill(c, 0, y, W, 1, [r, g, b]);
    if (y % 4 == 3) {
        let x = 0;
        while (x < W) {
            if ((x + y) % 2 == 0) {
                px(c, x, y, [255, 255, 255, 36]);
            }
            x = x + 1;
        }
    }
    y = y + 1;
}

// stars (deterministic hash) in the upper sky
let sy = 0;
while (sy < 26) {
    let sx = 0;
    while (sx < W) {
        let n = sin(sx * 12.9898 + sy * 78.233) * 43758.5453;
        let f = n - floor(n);
        if (f > 0.995) {
            px(c, sx, sy, [255, 255, 255]);
        }
        sx = sx + 1;
    }
    sy = sy + 1;
}

// sun glow + disc
gradient_circle_fill(c, 96, 30, 17, [255, 214, 150], [255, 180, 110, 0]);
circle_fill(c, 96, 30, 7, [255, 244, 205]);

// procedural ridge layers: per-column sine skylines, lit top edge
let ridge = fn(base, amp, seed, color, edge) {
    let x = 0;
    while (x < W) {
        let top = floor(base + sin(x * 0.045 + seed) * amp + sin(x * 0.13 + seed * 2.0) * amp * 0.4 + sin(x * 0.29 + seed * 3.1) * amp * 0.22);
        rect_fill(c, x, top, 1, H - top, color);
        px(c, x, top, edge);
        x = x + 1;
    }
};
ridge(30, 6, 1.7, [110, 130, 180], [170, 190, 220]);
ridge(44, 8, 4.2, [70, 90, 140], [130, 150, 190]);

// lake band (covers ridge bases with a straight far shore)
let ly = 58;
while (ly < 74) {
    let lr = 36 + (18 - 36) * (ly - 58) / 16;
    let lg = 58 + (30 - 58) * (ly - 58) / 16;
    let lb = 96 + (52 - 96) * (ly - 58) / 16;
    rect_fill(c, 0, ly, W, 1, [lr, lg, lb]);
    ly = ly + 1;
}

// near ridge behind lake top edge + dark foreground shore
ridge(52, 7, 8.9, [36, 44, 78], [80, 96, 140]);
rect_fill(c, 0, 58, W, 16, [22, 30, 52]);
ridge(72, 5, 13.3, [12, 16, 30], [40, 48, 76]);

// sun reflection shimmer on the lake
let ry = 60;
while (ry < 68) {
    let span = 2 + (ry - 58) / 2;
    let rx = 96 - span;
    while (rx < 96 + span) {
        let n = sin(rx * 8.31 + ry * 41.7) * 12543.2;
        let f = n - floor(n);
        if (f > 0.72) {
            px(c, rx, ry, [255, 214, 150, 130]);
        }
        rx = rx + 1;
    }
    ry = ry + 1;
}

// hooded figure with lantern on the foreground shore
polygon_fill(c, [[18, 74], [30, 74], [27, 58], [21, 58]], [10, 12, 20]);
circle_fill(c, 24, 55, 4, [16, 18, 28]);
gradient_circle_fill(c, 32, 62, 7, [255, 200, 90, 110], [255, 180, 80, 0]);
px(c, 32, 62, [255, 230, 160]);

// birds
line(c, 30, 16, 35, 13, [30, 38, 58]);
line(c, 35, 13, 40, 16, [30, 38, 58]);
line(c, 44, 22, 48, 20, [30, 38, 58, 180]);
line(c, 48, 20, 52, 22, [30, 38, 58, 180]);

save_png(c, "examples/output/pixel-landscape.png");
print("saved examples/output/pixel-landscape.png");
