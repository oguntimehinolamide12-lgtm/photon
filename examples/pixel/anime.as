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

// (ears stay covered by hair, as in the reference)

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

// face + gently pointed chin (reference proportion)
ellipse_fill(c, 180, 205, 84, 94, skin);
polygon_fill(c, [[138, 248], [222, 248], [180, 306]], skin);

// fringe: straight band with scalloped lower edge (reference bangs)
rect_fill(c, 100, 102, 160, 46, hair);
circle_fill(c, 114, 146, 15, hair);
circle_fill(c, 142, 150, 15, hair);
circle_fill(c, 170, 152, 15, hair);
circle_fill(c, 198, 150, 15, hair);
circle_fill(c, 226, 146, 15, hair);
circle_fill(c, 250, 140, 14, hair);
// strand highlights (thin lines, not patches)
line(c, 120, 112, 116, 150, hair_hi);
line(c, 150, 108, 148, 146, hair_hi);
line(c, 240, 116, 244, 148, hair_hi);

// (brows hidden under the fringe, as in the reference)

// eyes (reference proportion: huge, low, close together):
// white, iris, dark top shade, pupil, highlights, upper lash
ellipse_fill(c, 152, 230, 20, 29, white);
ellipse_fill(c, 208, 230, 20, 29, white);
circle_fill(c, 152, 232, 14, eye_blue);
circle_fill(c, 208, 232, 14, eye_blue);
ellipse_fill(c, 152, 224, 12, 8, eye_dark);
ellipse_fill(c, 208, 224, 12, 8, eye_dark);
circle_fill(c, 152, 235, 6, eye_dark);
circle_fill(c, 208, 235, 6, eye_dark);
circle_fill(c, 146, 226, 4, white);
circle_fill(c, 202, 226, 4, white);
line(c, 132, 216, 152, 207, hair_dark);
line(c, 152, 207, 172, 216, hair_dark);
line(c, 188, 216, 208, 207, hair_dark);
line(c, 208, 207, 228, 216, hair_dark);

// nose + mouth (small, low) + iris rings + secondary sparkle
line(c, 181, 246, 177, 256, skin_shadow);
// smile: two-stroke open grin + tongue tip
line(c, 168, 262, 180, 269, mouth_c);
line(c, 180, 269, 192, 262, mouth_c);
ellipse_fill(c, 180, 267, 5, 2, [255, 130, 140]);
circle(c, 152, 232, 14, eye_dark);
circle(c, 208, 232, 14, eye_dark);
px(c, 157, 242, white);
px(c, 213, 242, white);
// hair strand lines following the bob
line(c, 96, 160, 88, 300, hair_dark);
line(c, 264, 160, 272, 300, hair_dark);
line(c, 112, 140, 104, 250, hair_hi);
line(c, 248, 140, 256, 250, hair_hi);
ellipse_fill(c, 116, 262, 15, 6, blush);
ellipse_fill(c, 244, 262, 15, 6, blush);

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
