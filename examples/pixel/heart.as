// Pixel art from a string map — draw a heart at scale.
// Run: alloyscript run examples/pixel/heart.as  -> examples/output/heart.png

let rows = [
    ".XXX.......XXX.",
    ".XXXXXXXXXXXXX.",
    "XXWXXXXXXXXXXXX",
    "XXXXXXXXXXXXXXX",
    ".XXXXXXXXXXXXX.",
    ".XXXXXXXXXXXXX.",
    "..XXXXXXXXXXX..",
    "..XXXXXXXXXXX..",
    "...XXXXXXXXX...",
    "....XXXXXXX....",
    ".....XXXXX.....",
    ".....XXXXX.....",
    "......XXX......",
    ".......X......."
];

let scale = 10;
let ox = 25;
let oy = 25;
let c = canvas(200, 190);
fill(c, [16, 20, 28]);

let r = 0;
while (r < len(rows)) {
    let row = rows[r];
    let col = 0;
    while (col < len(row)) {
        let ch = row[col];
        if (ch == "X") {
            rect_fill(c, ox + col * scale, oy + r * scale, scale, scale, [232, 65, 98]);
        } else {
            if (ch == "W") {
                rect_fill(c, ox + col * scale, oy + r * scale, scale, scale, [255, 240, 244]);
            }
        }
        col = col + 1;
    }
    r = r + 1;
}

// sparkles
px(c, 18, 22, [255, 255, 255]);
px(c, 19, 22, [255, 255, 255]);
px(c, 18, 21, [255, 255, 255]);
px(c, 18, 23, [255, 255, 255]);
px(c, 162, 40, [255, 214, 90]);
px(c, 161, 40, [255, 214, 90]);
px(c, 163, 40, [255, 214, 90]);
px(c, 162, 39, [255, 214, 90]);
px(c, 162, 41, [255, 214, 90]);

save_png(c, "examples/output/heart.png");
print("saved examples/output/heart.png");
