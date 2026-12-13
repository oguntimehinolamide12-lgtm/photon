# Graphics, Pixel Art & Meshes in AlloyScript

AlloyScript draws with a tiny, dependency-free graphics core — designed
so AI models can generate correct drawing code from this one page.

## Values you'll use

- **Floats**: `1.5`, `2.0`, `1e3` — ints promote automatically in math
  (`1 + 0.5 == 1.5`). Hex ints too: `0x2dd4bf` (color-friendly).
- **Records**: `{x: 3, y: 4}` — field access `p.x`, index `p["x"]`.
  Records are the shape/point/color currency.
- **Colors**: `[r, g, b]`, `[r, g, b, a]`, packed int `0xRRGGBB`, or
  `{r: 255, g: 80, b: 80}`. Components clamp 0–255.

## Canvas API (`examples/pixel/`)

```alloyscript
let c = canvas(360, 420);              // dark-navy default fill
fill(c, [16, 20, 28]);                 // clear to a color
px(c, 10, 12, [255, 0, 0]);            // one pixel
line(c, 0, 0, 100, 50, [255, 255, 255]);
rect(c, 10, 10, 40, 24, color);        // outline
rect_fill(c, 10, 10, 40, 24, color);
circle(c, 60, 60, 18, color);          // outline (midpoint)
circle_fill(c, 60, 60, 18, color);
ellipse(c, 80, 40, 30, 12, color);     // outline (parametric)
ellipse_fill(c, 80, 40, 30, 12, color);
polygon(c, [[x,y], [x,y], ...], color);        // outline, auto-closes
polygon_fill(c, [[x,y], {x: 1, y: 2}, ...], color);
px_get(c, 10, 12);                     // -> [r, g, b, a]
save_png(c, "out.png");                // hand-rolled PNG encoder, no deps
```

Coordinates round to the nearest pixel; drawing outside the canvas is
clipped, never an error. All draw calls return the canvas, so they
compose: `px(rect_fill(c, ...), 1, 2, color)` works too.

**Pixel art recipe:** string maps + a scale loop (see
`examples/pixel/heart.as`) — each map char becomes a scaled rect.
Row strings index by character: `row[col]`.

**Anime recipe:** layered ellipses — back hair → ears → neck/body →
face → fringe circles → features (eye whites → iris → pupil →
highlight) → accessories. Working example: `examples/pixel/anime.as`
(outputs `examples/output/anime.png`).

## 3D meshes (`examples/mesh/`)

```alloyscript
let body = mesh_translate(mesh_cube(2.0), 0.0, 1.0, 0.0);
let head = mesh_translate(mesh_sphere(0.9, 16), 0.0, 3.1, 0.0);
let bot = mesh_merge(body, head);
bot = mesh_scale(bot, 0.72);
bot = mesh_translate(bot, 0.0, -1.35, 0.0);
save_obj(bot, "examples/output/robot.obj");   // Wavefront OBJ text
save_stl(bot, "examples/output/robot.stl");   // binary STL, computed normals
```

Primitives: `mesh_cube(size)`, `mesh_sphere(r, seg)`,
`mesh_cylinder(r, h, seg)`, `mesh_cone(r, h, seg)`.
Transforms (return new meshes): `mesh_translate(m, x, y, z)`,
`mesh_rotate(m, "x"|"y"|"z", degrees)`, `mesh_scale(m, s | x, y, z)`,
`mesh_merge(a, b)`. `type(m)` is `"MESH"`; printing shows counts.

## Math stdlib

`sin cos tan sqrt` (floats), `floor ceil round` (→ int), `pow`,
`abs/min/max` (int or float), `str(x)`, `code_at(s, i)`, `index_of(s, sub)`.

## Honest limits (v0)

- STL normals are computed from winding at export

## Text rendering

`draw_text(canvas, x, y, text, color, scale)` draws `text` with a
built-in 5x7 bitmap font. `scale` is a pixel multiplier: at `2`, each
font pixel becomes a 2x2 block.

```alloyscript
let c = canvas(220, 90);
fill(c, [16, 20, 28]);
draw_text(c, 12, 12, "HELLO", [255, 255, 255], 2);
draw_text(c, 12, 44, "SCALE 1", [255, 200, 80], 1);
save_png(c, "out.png");
```

## Gradients + alpha

Colors may include alpha — `[r, g, b, a]` — and all draw ops
alpha-blend over the destination (`a` is 0-255; 255 is opaque).

- `gradient_rect(canvas, x, y, w, h, top_color, bottom_color)` —
  vertical gradient, top to bottom
- `gradient_circle_fill(canvas, cx, cy, r, center_color, edge_color)` —
  radial gradient, center to edge

```alloyscript
let c = canvas(220, 140);
gradient_rect(c, 10, 10, 200, 120, [20, 40, 90], [200, 80, 40]);
gradient_circle_fill(c, 110, 70, 45, [255, 220, 120], [180, 30, 30]);
circle_fill(c, 60, 60, 18, [255, 255, 255, 128]);  // translucent, blends over the gradient
save_png(c, "out.png");
```

## Descending ranges

Ranges may descend. `..` excludes the end value, `..=` includes it:

```alloyscript
let down = 4..1;        // [4, 3, 2]
let down_incl = 4..=1;  // [4, 3, 2, 1]

let c = canvas(80, 40);
for (x in down_incl) {
    px(c, x * 12, 20, [255, 255, 255]);
}
```

## Mesh UVs and materials

All primitive constructors carry UVs: `mesh_cube(size)` has 24 verts
with per-face UVs, and `mesh_sphere(r, seg)`, `mesh_cylinder(r, h, seg)`,
and `mesh_cone(r, h, seg)` carry UVs too. `save_obj` writes `vt` lines
when UVs exist, and a sibling `.mtl` file when materials exist.

`mesh_material(mesh, name, color)` registers a material and returns
its index (int); `mesh_assign(mesh, index)` applies that material to
all faces.

```alloyscript
let m = mesh_cube(2.0);
let red = mesh_material(m, "red", [220, 40, 60]);
m = mesh_assign(m, red);
save_obj(m, "examples/output/cube.obj");  // writes cube.obj plus sibling cube.mtl
```

## Skinning

`mesh_skin(mesh, weights, transforms)` returns a new skinned mesh.

- `weights`: one `[bone0, w0, bone1, w1]` entry per vertex
  (24 entries for `mesh_cube`)
- `transforms`: array of flat 12-number row-major 3x4 matrices,
  `[r00, r01, r02, tx, r10, r11, r12, ty, r20, r21, r22, tz]`

```alloyscript
let m = mesh_cube(2.0);  // 24 verts
let weights = [
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0],
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0],
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0],
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0],
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0],
    [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0], [0, 1.0, 1, 0.0]
];
let transforms = [
    [1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 1.0,  0.0, 0.0, 1.0, 0.0],  // bone 0: translate y +1
    [1.0, 0.0, 0.0, 0.0,  0.0, 1.0, 0.0, 0.0,  0.0, 0.0, 1.0, 0.0]   // bone 1: identity (weight 0 above)
];
let posed = mesh_skin(m, weights, transforms);
save_obj(posed, "examples/output/skinned.obj");
```
