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

- No text rendering on canvas yet (draw glyphs as pixels/polygons)
- No gradients/alpha-blending builtins — loop bands/ellipses manually
  (the anime example's background is exactly that)
- Meshes are static geometry: no skinning, UVs, or materials;
  STL normals are computed from winding at export
- Ranges ascend only (`1..4`); descending ranges are empty
