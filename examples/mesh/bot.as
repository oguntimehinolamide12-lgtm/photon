// Programmatic 3D robot from mesh primitives -> OBJ + binary STL.
// Run: alloyscript run examples/mesh/bot.as
// Outputs: examples/output/robot.obj, examples/output/robot.stl

let body = mesh_translate(mesh_cube(2.0), 0.0, 1.0, 0.0);
let head = mesh_translate(mesh_sphere(0.9, 16), 0.0, 3.1, 0.0);
let eye_l = mesh_translate(mesh_sphere(0.18, 8), -0.34, 3.3, 0.78);
let eye_r = mesh_translate(mesh_sphere(0.18, 8), 0.34, 3.3, 0.78);
let antenna = mesh_translate(mesh_cylinder(0.05, 0.7, 8), 0.0, 4.25, 0.0);
let ant_tip = mesh_translate(mesh_sphere(0.14, 8), 0.0, 4.65, 0.0);
let arm_l = mesh_translate(mesh_rotate(mesh_cube(0.5), "z", 24.0), -1.45, 1.35, 0.0);
let arm_r = mesh_translate(mesh_rotate(mesh_cube(0.5), "z", -24.0), 1.45, 1.35, 0.0);
let leg_l = mesh_translate(mesh_cube(0.55), -0.5, -0.35, 0.0);
let leg_r = mesh_translate(mesh_cube(0.55), 0.5, -0.35, 0.0);

let bot = mesh_merge(body, head);
bot = mesh_merge(bot, eye_l);
bot = mesh_merge(bot, eye_r);
bot = mesh_merge(bot, antenna);
bot = mesh_merge(bot, ant_tip);
bot = mesh_merge(bot, arm_l);
bot = mesh_merge(bot, arm_r);
bot = mesh_merge(bot, leg_l);
bot = mesh_merge(bot, leg_r);

// Frame the whole robot: scale down and recentre vertically.
bot = mesh_scale(bot, 0.72);
bot = mesh_translate(bot, 0.0, -1.35, 0.0);

save_obj(bot, "examples/output/robot.obj");
save_stl(bot, "examples/output/robot.stl");
print(bot);
print("saved examples/output/robot.obj + robot.stl");
