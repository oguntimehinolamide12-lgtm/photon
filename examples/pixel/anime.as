// Programmatic anime character (chibi) drawn entirely in AlloyScript.
// Run: alloyscript run examples/pixel/anime.as  -> examples/output/anime.png

let skin = [255, 214, 178];
let skin_shadow = [238, 178, 138];
let hair = [86, 52, 36];
let hair_dark = [56, 34, 24];
let hair_hi = [112, 74, 50];
let eye_blue = [56, 132, 255];
let eye_dark = [24, 40, 90];
let white = [255, 255, 255];
let mouth_c = [190, 70, 80];
let blush = [255, 152, 160];
let shirt = [45, 212, 191];
let shirt_dark = [24, 168, 150];

let c = canvas(360, 420);

// background gradient (vertical bands, integer lerp)
let gy = 0;
while (gy < 420) {
    let r = 28 + (14 - 28) * gy / 420;
    let g = 38 + (20 - 38) * gy / 420;
    let b = 56 + (30 - 56) * gy / 420;
    rect_fill(c, 0, gy, 360, 6, [r, g, b]);
    gy = gy + 6;
}

// back hair mass + side locks
ellipse_fill(c, 180, 215, 118, 152, hair);
ellipse_fill(c, 80, 250, 27, 88, hair);
ellipse_fill(c, 280, 250, 27, 88, hair_dark);

// ears (before face so face overlaps inner edges)
circle_fill(c, 98, 218, 13, skin);
circle_fill(c, 262, 218, 13, skin);

// neck + body/shirt
rect_fill(c, 164, 322, 32, 36, skin_shadow);
// chin shadow where face meets neck
ellipse_fill(c, 180, 328, 16, 7, [238, 178, 138, 150]);
polygon_fill(c, [[112, 420], [136, 350], [224, 350], [248, 420]], shirt);
polygon_fill(c, [[200, 350], [224, 350], [248, 420], [200, 420]], shirt_dark);
polygon_fill(c, [[158, 350], [202, 350], [180, 376]], white);
// shirt folds
line(c, 156, 384, 150, 418, shirt_dark);
line(c, 204, 384, 210, 418, shirt_dark);

// face
ellipse_fill(c, 180, 205, 84, 94, skin);

// fringe: overlapping hair circles across the forehead + center point
circle_fill(c, 180, 120, 36, hair);
circle_fill(c, 132, 134, 30, hair);
circle_fill(c, 228, 134, 30, hair);
circle_fill(c, 104, 162, 24, hair);
circle_fill(c, 256, 162, 24, hair);
polygon_fill(c, [[170, 116], [190, 116], [180, 154]], hair_dark);
// hair shine
ellipse_fill(c, 118, 122, 20, 5, hair_hi);
ellipse_fill(c, 244, 146, 10, 4, hair_hi);

// brows (double-stroke for weight)
line(c, 148, 180, 172, 176, hair_dark);
line(c, 148, 183, 172, 179, hair_dark);
line(c, 188, 176, 212, 180, hair_dark);
line(c, 188, 179, 212, 183, hair_dark);

// eyes: white, iris, pupil, highlight, upper lash
ellipse_fill(c, 146, 210, 17, 22, white);
ellipse_fill(c, 214, 210, 17, 22, white);
circle_fill(c, 146, 212, 11, eye_blue);
circle_fill(c, 214, 212, 11, eye_blue);
circle_fill(c, 146, 214, 5, eye_dark);
circle_fill(c, 214, 214, 5, eye_dark);
circle_fill(c, 142, 206, 3, white);
circle_fill(c, 210, 206, 3, white);
line(c, 131, 196, 146, 189, hair_dark);
line(c, 146, 189, 161, 197, hair_dark);
line(c, 199, 197, 214, 189, hair_dark);
line(c, 214, 189, 229, 196, hair_dark);

// nose + mouth + blush
line(c, 181, 230, 177, 240, skin_shadow);
ellipse_fill(c, 180, 260, 10, 5, mouth_c);
ellipse_fill(c, 180, 263, 6, 3, [255, 130, 140]);
// iris rings + extra sparkle in the eyes
circle(c, 146, 212, 11, eye_dark);
circle(c, 214, 212, 11, eye_dark);
px(c, 149, 218, white);
px(c, 217, 218, white);
// eyelid creases
line(c, 134, 188, 158, 184, hair_dark);
line(c, 202, 184, 226, 188, hair_dark);
// hair strand lines following the bob
line(c, 96, 160, 88, 300, hair_dark);
line(c, 264, 160, 272, 300, hair_dark);
line(c, 112, 140, 104, 250, hair_hi);
line(c, 248, 140, 256, 250, hair_hi);
ellipse_fill(c, 117, 246, 16, 7, blush);
ellipse_fill(c, 243, 246, 16, 7, blush);

// ribbon (right side) + sparkles
ellipse_fill(c, 250, 112, 20, 11, [255, 90, 120]);
ellipse_fill(c, 284, 112, 20, 11, [255, 90, 120]);
circle_fill(c, 267, 112, 7, [220, 50, 90]);
px(c, 70, 90, white);
px(c, 69, 90, white);
px(c, 71, 90, white);
px(c, 70, 89, white);
px(c, 70, 91, white);
px(c, 300, 70, [255, 214, 90]);
px(c, 299, 70, [255, 214, 90]);
px(c, 301, 70, [255, 214, 90]);
px(c, 300, 69, [255, 214, 90]);
px(c, 300, 71, [255, 214, 90]);

// name tag across the shirt
draw_text(c, 114, 392, "ALLOYSCRIPT", [255, 255, 255], 2);

save_png(c, "examples/output/anime.png");
print("saved examples/output/anime.png");
