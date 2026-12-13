// Graphics suite demo: gradients, alpha blending, radial sun, text.
// Run: alloyscript run examples/graphics/demo.as -> examples/output/demo.png

let c = canvas(320, 180);

// sunset sky gradient
gradient_rect(c, 0, 0, 320, 130, [24, 32, 68], [255, 140, 90]);
// sun: radial gradient + hot core
gradient_circle_fill(c, 160, 108, 44, [255, 220, 120], [255, 120, 60]);
circle_fill(c, 160, 108, 16, [255, 240, 180]);

// translucent mountain silhouettes (alpha-blended over the sky)
polygon_fill(c, [[0, 130], [90, 74], [180, 130]], [30, 28, 52, 200]);
polygon_fill(c, [[120, 130], [220, 86], [320, 130]], [22, 20, 44, 215]);

// ground gradient
gradient_rect(c, 0, 130, 320, 50, [24, 20, 36], [10, 12, 20]);

// text: title + subtitle in the bitmap font
draw_text(c, 18, 12, "NEON SUNSET", [255, 255, 255], 2);
draw_text(c, 18, 152, "alloyscript graphics", [45, 212, 191], 1);

save_png(c, "examples/output/demo.png");
print("saved examples/output/demo.png");
