use alloyscript::eval_source;

fn eval_display(source: &str) -> String {
    let (result, _) = eval_source(source).unwrap_or_else(|e| panic!("eval error for {:?}: {}", source, e));
    result.to_string()
}

fn eval_int(source: &str, expected: i64) {
    assert_eq!(eval_display(source), expected.to_string(), "source: {}", source);
}

#[test]
fn arithmetic_and_precedence() {
    eval_int("5 + 5 * 2;", 15);
    eval_int("(5 + 5) * 2;", 20);
    eval_int("50 / 2 * 2 + 10 - 5;", 55);
    eval_int("5 * 2 + 10;", 20);
    eval_int("10 % 3;", 1);
    eval_int("-5;", -5);
}

#[test]
fn let_bindings() {
    eval_int("let a = 5; a;", 5);
    eval_int("let a = 5; let b = a * 2; b;", 10);
    eval_int("let a = 5; let b = a; let c = a + b + 5; c;", 15);
}

#[test]
fn conditionals() {
    eval_int("if (true) { 10 };", 10);
    eval_int("if (false) { 10 } else { 20 };", 20);
    eval_int("if (1 < 2) { 10 } else { 20 };", 10);
    eval_int("if (1 > 2) { 10 } else { 20 };", 20);
    assert_eq!(eval_display("if (1 > 2) { 10 };"), "null");
}

#[test]
fn booleans() {
    assert_eq!(eval_display("1 < 2;"), "true");
    assert_eq!(eval_display("1 > 2;"), "false");
    assert_eq!(eval_display("1 == 1;"), "true");
    assert_eq!(eval_display("1 != 1;"), "false");
    assert_eq!(eval_display("!true;"), "false");
    assert_eq!(eval_display("!(1 < 2);"), "false");
}

#[test]
fn functions_and_closures() {
    eval_int("let identity = fn(x) { x; }; identity(5);", 5);
    eval_int("let add = fn(x, y) { x + y; }; add(5, 5);", 10);
    eval_int("let add = fn(x, y) { x + y; }; add(5 + 5, 5 + 5);", 20);
    eval_int("let x = 10; let addx = fn(y) { x + y; }; addx(5);", 15);
    eval_int("fn(x) { x; }(5);", 5);
}

#[test]
fn recursion_fibonacci() {
    eval_int(
        "let fib = fn(x) { if (x < 2) { x } else { fib(x - 1) + fib(x - 2) } }; fib(10);",
        55,
    );
}

#[test]
fn strings_and_builtins() {
    assert_eq!(eval_display("\"hello\" + \" \" + \"world\";"), "hello world");
    eval_int("len(\"alloyscript\");", 11);
    assert_eq!(eval_display("type(42);"), "INTEGER");
    assert_eq!(eval_display("type(\"x\");"), "STRING");
}

#[test]
fn print_is_captured() {
    let (_, output) = eval_source("print(\"hello photon\"); print(40 + 2);").unwrap();
    assert_eq!(output, vec!["hello photon".to_string(), "42".to_string()]);
}

#[test]
fn return_early_exits_program() {
    eval_int("return 10; 9;", 10);
    eval_int("9; return 2 * 5; 9;", 10);
}

#[test]
fn arrays_and_indexing() {
    eval_int("[1, 2 * 2, 3][1];", 4);
    eval_int("len([1, 2, 3]);", 3);
    eval_int("let a = [10, 20, 30]; a[0] + a[2];", 40);
    eval_int("[[1, 2], [3, 4]][1][0];", 3);
    assert_eq!(eval_display("\"alloyscript\"[0];"), "a");
    assert_eq!(eval_display("type([1, 2]);"), "ARRAY");

    let err = eval_source("[1, 2][5];").unwrap_err();
    assert!(err.contains("out of bounds"), "unexpected error: {}", err);
}

#[test]
fn runaway_recursion_is_contained() {
    let err = eval_source("let f = fn(x) { f(x + 1) }; f(0);").unwrap_err();
    assert!(
        err.contains("recursion limit"),
        "unexpected error: {}",
        err
    );
}

#[test]
fn assignment_and_loops() {
    eval_int("let x = 5; x = x + 1; x;", 6);
    eval_int("let i = 0; let sum = 0; while (i < 5) { sum = sum + i; i = i + 1; }; sum;", 10);
    eval_int("let total = 0; for (x in [1, 2, 3, 4]) { total = total + x; }; total;", 10);
    assert_eq!(
        eval_display("let s = \"\"; for (c in \"abc\") { s = s + c; }; s;"),
        "abc"
    );
    // Assignment inside a function mutates the captured outer binding.
    eval_int(
        "let n = 0; let inc = fn() { n = n + 1; }; inc(); inc(); n;",
        2,
    );
}

#[test]
fn assignment_to_undeclared_is_an_error() {
    let err = eval_source("nope = 5;").unwrap_err();
    assert!(err.contains("undeclared"), "unexpected error: {}", err);
}

#[test]
fn fuel_limit_errors_instead_of_hanging() {
    use alloyscript::{Env, Interpreter, Lexer, Parser};
    let program = Parser::new(Lexer::new("let i = 0; while (true) { i = i + 1; }"))
        .parse_program()
        .unwrap();
    let mut interp = Interpreter::with_limits(2_000, 256);
    let err = interp.eval_program(&program, &Env::new()).unwrap_err();
    assert!(err.contains("fuel"), "unexpected error: {}", err);
}

#[test]
fn string_escapes() {
    assert_eq!(eval_display("\"a\\n\\tb\";"), "a\n\tb");
    assert_eq!(eval_display("\"quote: \\\"hi\\\"\";"), "quote: \"hi\"");
    assert_eq!(eval_display("\"back\\\\slash\";"), "back\\slash");
    assert_eq!(eval_display("\"unknown escape \\q\";"), "unknown escape q");
}

#[test]
fn deep_nesting_does_not_overflow() {
    let source = format!("{}1{}", "(".repeat(1000), ")".repeat(1000));
    eval_int(&source, 1);
    let source = format!("let x = [{}]; x[0];", "1, ".repeat(200) + "1");
    eval_int(&source, 1);
}

#[test]
fn host_namespace_calls_delegate_to_host() {
    use alloyscript::{eval_source_with_host, Object};
    let host = |name: &str, args: Vec<Object>| -> Result<Object, String> {
        match name {
            "photon.echo" => Ok(args.into_iter().next().unwrap_or(Object::Null)),
            "photon.answer" => Ok(Object::Int(42)),
            other => Err(format!("unknown host fn {}", other)),
        }
    };
    let (result, _) = eval_source_with_host("photon.echo(\"hi\");", host).unwrap();
    assert_eq!(result, "hi");

    let host2 = |_name: &str, _args: Vec<Object>| -> Result<Object, String> {
        Ok(Object::Int(42))
    };
    let (result, _) = eval_source_with_host("photon.answer();", host2).unwrap();
    assert_eq!(result, "42");

    // Nested namespaces chain: photon.sessions.create(...)
    let host3 = |name: &str, _args: Vec<Object>| -> Result<Object, String> {
        match name {
            "photon.sessions.create" => Ok(Object::Str("ses_test_1".to_string())),
            other => Err(format!("unknown host fn {}", other)),
        }
    };
    let (result, _) =
        eval_source_with_host("photon.sessions.create(\"fake\", \"/tmp\");", host3).unwrap();
    assert_eq!(result, "ses_test_1");
}

#[test]
fn core_photon_builtins_work_without_host() {
    let (result, output) = eval_source("photon.log(\"hello\");").unwrap();
    assert_eq!(result, "null");
    assert_eq!(output, vec!["[photon] hello".to_string()]);

    let (result, _) = eval_source("photon.time();").unwrap();
    let secs: i64 = result.parse().unwrap();
    assert!(secs > 1_000_000_000, "expected unix seconds, got {}", secs);

    let err = eval_source("photon.providers();").unwrap_err();
    assert!(err.contains("unavailable"), "unexpected error: {}", err);

    let err = eval_source("let x = 5; x.foo;").unwrap_err();
    assert!(err.contains("member access"), "unexpected error: {}", err);
}

#[test]
fn logic_operators_short_circuit() {
    assert_eq!(eval_display("true && true;"), "true");
    assert_eq!(eval_display("true && false;"), "false");
    assert_eq!(eval_display("false || true;"), "true");
    // Right side must not run when the outcome is already decided.
    eval_int("let x = 0; let inc = fn() { x = x + 1; true }; false && inc(); x;", 0);
    eval_int("let x = 0; let inc = fn() { x = x + 1; true }; true || inc(); x;", 0);
    eval_int("let x = 0; let inc = fn() { x = x + 1; true }; false || inc(); x;", 1);
}

#[test]
fn break_and_continue() {
    eval_int("let i = 0; while (true) { i = i + 1; if (i >= 3) { break; } }; i;", 3);
    eval_int(
        "let s = 0; for (x in [1, 2, 3, 4]) { if (x == 2) { continue; }; s = s + x; }; s;",
        8,
    );
    let err = eval_source("break;").unwrap_err();
    assert!(err.contains("outside loop"), "unexpected error: {}", err);
}

#[test]
fn string_interpolation_and_escapes_expand() {
    assert_eq!(eval_display("let n = \"photon\"; \"hi ${n}!\";"), "hi photon!");
    assert_eq!(eval_display("\"sum=${1 + 2}\";"), "sum=3");
    assert_eq!(eval_display("\"lit \\${not code}\";"), "lit ${not code}");
}

#[test]
fn stdlib_strings_and_math() {
    assert_eq!(eval_display("upper(\"aBc\");"), "ABC");
    assert_eq!(eval_display("lower(\"AbC\");"), "abc");
    assert_eq!(eval_display("trim(\"  x  \");"), "x");
    assert_eq!(eval_display("contains(\"alloyscript\", \"script\");"), "true");
    assert_eq!(eval_display("replace(\"a-b-a\", \"a\", \"x\");"), "x-b-x");
    assert_eq!(eval_display("join(split(\"a,b,c\", \",\"), \"-\");"), "a-b-c");
    eval_int("abs(-7);", 7);
    eval_int("min(3, 9);", 3);
    eval_int("max(3, 9);", 9);
    eval_int("len(split(\"a,b\", \",\"));", 2);
}

#[test]
fn parse_errors_carry_line_numbers() {
    let err = eval_source("let a = 5;\nlet = 3;").unwrap_err();
    assert!(err.contains("line 2"), "unexpected error: {}", err);
}

#[test]
fn import_shares_environment_and_detects_cycles() {
    let dir = std::env::temp_dir().join(format!("alloyscript-import-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.as");
    std::fs::write(&lib, "let greeting = \" imported\"; let double = fn(x) { x * 2 };\n").unwrap();
    let source = format!("import \"{}\"; greeting;", lib.display());
    assert_eq!(eval_display(&source), " imported");

    let a = dir.join("a.as");
    let b = dir.join("b.as");
    std::fs::write(&a, format!("import \"{}\";\n", b.display())).unwrap();
    std::fs::write(&b, format!("import \"{}\";\n", a.display())).unwrap();
    let err = eval_source(&format!("import \"{}\";", a.display())).unwrap_err();
    assert!(err.contains("cycle"), "unexpected error: {}", err);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn formatter_is_idempotent_and_preserves_semantics() {
    use alloyscript::{format::format_program, Lexer, Parser};
    let source = "let fib=fn(x){if(x<2){x}else{fib(x-1)+fib(x-2)}};let r=fib(10);r;";
    let program = Parser::new(Lexer::new(source)).parse_program().unwrap();
    let once = format_program(&program);
    let reparsed = Parser::new(Lexer::new(&once)).parse_program().unwrap();
    let twice = format_program(&reparsed);
    assert_eq!(once, twice, "formatter not idempotent:\n{}", once);
    let (result, _) = eval_source(&once).unwrap();
    assert_eq!(result, "55");
}

#[test]
fn try_catch_recovers_errors() {
    assert_eq!(
        eval_display("let msg = \"no\"; try { msg = 1 / 0; } catch (e) { msg = e; }; msg;")
            .contains("division by zero")
            .then(|| "caught".to_string())
            .unwrap_or_default(),
        "caught"
    );
    eval_int("try { 1 / 0; } catch (e) { 7 };", 7);
    // Return inside try still returns from the function.
    eval_int("let f = fn() { try { return 3; } catch (e) { 9 } }; f();", 3);
}

#[test]
fn pipe_operator_chains_calls() {
    eval_int("3 |> abs;", 3);
    eval_int("\"a,b,c\" |> split(\",\") |> len();", 3);
    eval_int("let double = fn(x) { x * 2 }; 21 |> double;", 42);
    assert_eq!(eval_display("\" x \" |> trim() |> upper();"), "X");
}

#[test]
fn ranges_build_arrays() {
    assert_eq!(eval_display("(1..4);"), "[1, 2, 3]");
    assert_eq!(eval_display("(1..=3);"), "[1, 2, 3]");
    eval_int("len(5..5);", 0);
    eval_int("let s = 0; for (i in 1..=4) { s = s + i; }; s;", 10);
    let err = eval_source("[0..999999];").unwrap_err();
    assert!(err.contains("too large"), "unexpected error: {}", err);
}

#[test]
fn assert_and_locals_builtins() {
    assert_eq!(eval_display("assert(1 < 2);"), "null");
    let err = eval_source("assert(false, \"nope\");").unwrap_err();
    assert!(err.contains("assertion failed: nope"), "unexpected: {}", err);

    let shown = eval_display("let alpha = 1; let beta = \"two\"; locals();");
    assert!(shown.contains("alpha=1"), "locals: {}", shown);
    assert!(shown.contains("beta=two"), "locals: {}", shown);
}

#[test]
fn wall_clock_deadline_bounds_loops() {
    use alloyscript::{Env, Interpreter, Lexer, Parser};
    let program = Parser::new(Lexer::new("let i = 0; while (true) { i = i + 1; }"))
        .parse_program()
        .unwrap();
    let mut interp = Interpreter::with_limits(100_000_000, 256).with_timeout(0);
    let err = interp.eval_program(&program, &Env::new()).unwrap_err();
    assert!(err.contains("time limit"), "unexpected error: {}", err);
}

#[test]
fn runtime_errors_carry_call_context() {
    let err = eval_source("let boom = fn() { 1 / 0; }; boom();").unwrap_err();
    assert!(err.contains("in boom()"), "unexpected error: {}", err);
    assert!(err.contains("division by zero"), "unexpected: {}", err);
    // Deep recursion annotates once (innermost frame), not per level.
    let err = eval_source("let f = fn(x) { if (x <= 0) { 1 / 0; } else { f(x - 1) } }; f(5);")
        .unwrap_err();
    assert_eq!(err.matches("in f()").count(), 1, "error: {}", err);
}

#[test]
fn runtime_errors_carry_statement_spans() {
    let err = eval_source("let a = 1;\nlet b = a / 0;\nb;").unwrap_err();
    assert!(err.contains("(line 2:"), "unexpected error: {}", err);

    // Span survives through a call frame: innermost statement line.
    let err = eval_source("let boom = fn() {\n  1 / 0;\n};\nboom();").unwrap_err();
    assert!(err.contains("in boom()"), "unexpected error: {}", err);
    assert!(err.contains("(line 2:"), "unexpected error: {}", err);
}

#[test]
fn aliased_import_creates_module_namespace() {
    let dir = std::env::temp_dir().join(format!("alloyscript-module-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("mathlib.as");
    std::fs::write(&lib, "let base = 100; let double = fn(x) { x * 2 };\n").unwrap();

    let source = format!("import \"{}\" as math; math.double(21);", lib.display());
    eval_int(&source, 42);
    let source = format!("import \"{}\" as math; math.base;", lib.display());
    eval_int(&source, 100);

    // Aliased imports do not leak bindings into the importer scope.
    let source = format!("import \"{}\" as math; double(1);", lib.display());
    let err = eval_source(&source).unwrap_err();
    assert!(err.contains("identifier not found"), "unexpected: {}", err);

    // Unknown module members are clean errors.
    let source = format!("import \"{}\" as math; math.nope();", lib.display());
    let err = eval_source(&source).unwrap_err();
    assert!(err.contains("no member"), "unexpected: {}", err);

    assert_eq!(eval_display(&format!("import \"{}\" as m; type(m);", lib.display())), "MODULE");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn index_assignment_concat_and_new_builtins() {
    eval_int("let a = [1, 2, 3]; a[1] = 99; a[1];", 99);
    assert_eq!(eval_display("let a = [1, 2]; a = a + [3]; a;"), "[1, 2, 3]");
    assert_eq!(eval_display("str(40 + 2);"), "42");
    eval_int("code_at(\"ABC\", 1);", 66);
    eval_int("index_of(\"hello\", \"ll\");", 2);
    eval_int("index_of(\"hello\", \"zz\");", -1);
    let err = eval_source("let a = [1]; a[5] = 9;").unwrap_err();
    assert!(err.contains("out of bounds"), "unexpected: {}", err);
}

#[test]
fn floats_hex_and_math() {
    assert_eq!(eval_display("1.5 + 2.25;"), "3.75");
    assert_eq!(eval_display("1 + 0.5;"), "1.5");
    assert_eq!(eval_display("2.5 * 2;"), "5");
    assert_eq!(eval_display("0xff;"), "255");
    assert_eq!(eval_display("0x2dd4bf;"), "3003583");
    assert_eq!(eval_display("1.5 > 1;"), "true");
    assert_eq!(eval_display("type(1.5);"), "FLOAT");
    assert_eq!(eval_display("sin(0.0);"), "0");
    assert_eq!(eval_display("sqrt(16.0);"), "4");
    eval_int("floor(1.9);", 1);
    eval_int("ceil(1.1);", 2);
    eval_int("round(2.5);", 3);
    assert_eq!(eval_display("pow(2.0, 10.0);"), "1024");
    assert_eq!(eval_display("abs(-1.5);"), "1.5");
    assert_eq!(eval_display("min(1, 2.5);"), "1");
    // Range still lexes as range, not float member access.
    assert_eq!(eval_display("(1..3);"), "[1, 2]");
}

#[test]
fn records_are_first_class_shapes() {
    eval_int("let p = {x: 3, y: 4}; p.x + p.y;", 7);
    eval_int("let p = {x: 3, y: 4}; p[\"y\"];", 4);
    assert_eq!(eval_display("type({x: 1});"), "RECORD");
    assert_eq!(eval_display("{x: 1, y: 2};"), "{x: 1, y: 2}");
    let err = eval_source("let p = {x: 1}; p.z;").unwrap_err();
    assert!(err.contains("no field"), "unexpected: {}", err);
}

#[test]
fn canvas_drawing_and_png_export() {
    let dir = std::env::temp_dir().join(format!("alloyscript-canvas-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("drawing.png");
    let source = format!(
        "let c = canvas(32, 24); fill(c, [10, 20, 30]); px(c, 3, 4, [255, 0, 0]); \
         line(c, 0, 0, 31, 23, [0, 255, 0]); rect_fill(c, 20, 2, 6, 5, 0x2dd4bf); \
         circle_fill(c, 8, 16, 4, [255, 255, 255]); ellipse_fill(c, 24, 16, 6, 3, [255, 255, 0]); \
         save_png(c, \"{}\"); px_get(c, 3, 4);",
        path.display()
    );
    assert_eq!(eval_display(&source), "[255, 0, 0, 255]");

    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..8], &[137, 80, 78, 71, 13, 10, 26, 10], "PNG signature");
    assert_eq!(&bytes[12..16], b"IHDR");
    // IHDR width/height big-endian at bytes 16..24.
    assert_eq!(&bytes[16..20], &32u32.to_be_bytes());
    assert_eq!(&bytes[20..24], &24u32.to_be_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mesh_generation_and_export() {
    let dir = std::env::temp_dir().join(format!("alloyscript-mesh-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    assert_eq!(eval_display("type(mesh_cube(2.0));"), "MESH");
    // cube: 24 verts (per-face UVs) / 12 faces — verified through OBJ text.
    let obj = dir.join("cube.obj");
    eval_display(&format!("save_obj(mesh_cube(2.0), \"{}\");", obj.display()));
    let text = std::fs::read_to_string(&obj).unwrap();
    assert_eq!(text.matches("\nv ").count() + usize::from(text.starts_with("v ")), 24);
    assert_eq!(text.matches("\nvt ").count(), 24);
    assert_eq!(text.matches("\nf ").count(), 12);
    assert!(text.contains("f 1 2 3") || text.contains("\nf "), "obj faces: {}", &text[..120.min(text.len())]);

    let stl = dir.join("ball.stl");
    let moved = format!(
        "let m = mesh_sphere(1.0, 8); m = mesh_translate(m, 1.0, 2.0, 3.0); m = mesh_merge(m, mesh_cube(1.0)); \
         save_stl(m, \"{}\"); save_obj(m, \"{}\"); type(m);",
        stl.display(),
        dir.join("ball.obj").display()
    );
    assert_eq!(eval_display(&moved), "MESH");
    let bytes = std::fs::read(&stl).unwrap();
    let count = u32::from_le_bytes(bytes[80..84].try_into().unwrap());
    assert_eq!(bytes.len(), 84 + count as usize * 50);
    assert!(count > 50, "sphere+cube faces: {}", count);

    eval_int("let m = mesh_cube(2.0); m = mesh_scale(m, 2.0); 1;", 1);
    let err = eval_source("mesh_rotate(mesh_cube(1.0), \"w\", 45.0);").unwrap_err();
    assert!(err.contains("axis"), "unexpected: {}", err);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_gradients_alpha_and_descending_ranges() {
    // Text: 'A' top row is 01110 in the 5x7 font.
    let (result, _) = eval_source(
        "let c = canvas(16, 9); fill(c, [10, 10, 10]); draw_text(c, 1, 1, \"A\", [255, 255, 255], 1); px_get(c, 2, 1);",
    )
    .unwrap();
    assert_eq!(result, "[255, 255, 255, 255]");
    let (result, _) = eval_source(
        "let c = canvas(16, 9); fill(c, [10, 10, 10]); draw_text(c, 1, 1, \"A\", [255, 255, 255], 1); px_get(c, 1, 1);",
    )
    .unwrap();
    assert_eq!(result, "[10, 10, 10, 255]");

    // Gradients: vertical rect endpoints + radial circle center.
    let (result, _) = eval_source(
        "let c = canvas(4, 4); gradient_rect(c, 0, 0, 4, 4, [0, 0, 0], [255, 255, 255]); px_get(c, 0, 3);",
    )
    .unwrap();
    assert_eq!(result, "[255, 255, 255, 255]");
    let (result, _) = eval_source(
        "let c = canvas(4, 4); gradient_rect(c, 0, 0, 4, 4, [0, 0, 0], [255, 255, 255]); px_get(c, 0, 0);",
    )
    .unwrap();
    assert_eq!(result, "[0, 0, 0, 255]");
    let (result, _) = eval_source(
        "let c = canvas(9, 9); fill(c, [0, 0, 0]); gradient_circle_fill(c, 4, 4, 4, [255, 0, 0], [0, 0, 255]); px_get(c, 4, 4);",
    )
    .unwrap();
    assert_eq!(result, "[255, 0, 0, 255]");

    // Alpha blending: half-alpha red over black -> mid red, opaque out.
    let (result, _) = eval_source(
        "let c = canvas(2, 2); fill(c, [0, 0, 0]); px(c, 0, 0, [255, 0, 0, 128]); px_get(c, 0, 0);",
    )
    .unwrap();
    assert_eq!(result, "[128, 0, 0, 255]");

    // Descending ranges.
    assert_eq!(eval_display("(4..1);"), "[4, 3, 2]");
    assert_eq!(eval_display("(4..=1);"), "[4, 3, 2, 1]");
    eval_int("let s = 0; for (i in 3..=1) { s = s + i; }; s;", 6);
}

#[test]
fn mesh_materials_and_skinning() {
    let dir = std::env::temp_dir().join(format!("alloyscript-mesh2-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Materials: assign returns index; OBJ gains usemtl + sibling .mtl.
    let obj = dir.join("mat.obj");
    let src = format!(
        "let m = mesh_cube(2.0); let i = mesh_material(m, \"neon\", [45, 212, 191]); m = mesh_assign(m, i); save_obj(m, \"{}\"); i;",
        obj.display()
    );
    let (result, _) = eval_source(&src).unwrap();
    assert_eq!(result, "0");
    let text = std::fs::read_to_string(&obj).unwrap();
    assert!(text.contains("usemtl neon"), "obj: {}", &text[..200.min(text.len())]);
    let mtl = std::fs::read_to_string(dir.join("mat.mtl")).unwrap();
    assert!(mtl.contains("newmtl neon") && mtl.contains("Kd "), "mtl: {}", mtl);

    // Skinning: single bone translating +10 in x moves every vertex.
    let weights = vec!["[0, 1.0, -1, 0.0]"; 24].join(", ");
    let skinned_obj = dir.join("skinned.obj");
    let src = format!(
        "let w = [{weights}]; let t = [[1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]]; \
         let m = mesh_skin(mesh_cube(2.0), w, t); save_obj(m, \"{}\"); type(m);",
        skinned_obj.display()
    );
    let (result, _) = eval_source(&src).unwrap();
    assert_eq!(result, "MESH");
    let text = std::fs::read_to_string(&skinned_obj).unwrap();
    let first_v = text.lines().next().unwrap();
    // Cube corner x=-1 translated by +10 -> 9.
    assert!(first_v.starts_with("v 9 ") || first_v.starts_with("v 9.0"), "first vert: {}", first_v);

    // Bad bone index is a clean error.
    let bad_weights = format!("[5, 1.0, -1, 0.0]{}", ", [0, 1.0, -1, 0.0]".repeat(23));
    let err = eval_source(&format!(
        "mesh_skin(mesh_cube(1.0), [{bad_weights}], [[1.0,0.0,0.0,0.0, 0.0,1.0,0.0,0.0, 0.0,0.0,1.0,0.0]]);"
    ))
    .unwrap_err();
    assert!(err.contains("bone"), "unexpected: {}", err);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn json_and_functional_stdlib() {
    // JSON round-trip through records/arrays/escapes.
    assert_eq!(
        eval_display("let v = json_parse(\"{\\\"name\\\": \\\"photon\\\", \\\"n\\\": 42, \\\"xs\\\": [1, 2.5, true, null]}\"); v.name;"),
        "photon"
    );
    eval_int("let v = json_parse(\"[1, 2, 3]\"); v[1];", 2);
    assert_eq!(
        eval_display("json_stringify({b: 2, a: [1, \"x\"]});"),
        "{\"a\":[1,\"x\"],\"b\":2}"
    );
    assert_eq!(eval_display("json_stringify(json_parse(\"{\\\"k\\\": \\\"a\\\\nb\\\"}\"));"), "{\"k\":\"a\\nb\"}");
    assert_eq!(eval_display("type(json_parse(\"1.5\"));"), "FLOAT");
    assert!(eval_source("json_parse(\"{\");").is_err());
    assert!(eval_source("json_stringify(canvas(1, 1));").is_err());

    // map/filter/reduce + record helpers + string tools.
    assert_eq!(eval_display("map([1, 2, 3], fn(x) { x * 2 });"), "[2, 4, 6]");
    assert_eq!(eval_display("filter([1, 2, 3, 4], fn(x) { x % 2 == 0 });"), "[2, 4]");
    eval_int("reduce([1, 2, 3, 4], 0, fn(acc, x) { acc + x });", 10);
    assert_eq!(eval_display("keys({b: 1, a: 2});"), "[a, b]");
    assert_eq!(eval_display("values({b: 1, a: 2});"), "[2, 1]");
    assert_eq!(eval_display("has({x: 1}, \"x\");"), "true");
    assert_eq!(eval_display("has({x: 1}, \"y\");"), "false");
    assert_eq!(eval_display("slice(\"alloyscript\", 0, 5);"), "alloyscript".replace("script", ""));
    assert_eq!(eval_display("repeat(\"ab\", 3);"), "ababab");
    assert_eq!(eval_display("reverse(\"abc\");"), "cba");
    assert_eq!(eval_display("starts_with(\"photon\", \"pho\");"), "true");
    assert_eq!(eval_display("ends_with(\"photon\", \"ton\");"), "true");
    assert_eq!(eval_display("range(4);"), "[0, 1, 2, 3]");
    assert!(eval_display("pi();").starts_with("3.14159"));
}

#[test]
fn errors_are_reported() {
    let err = eval_source("foobar;").unwrap_err();
    assert!(err.contains("foobar"), "unexpected error: {}", err);

    let err = eval_source("5 + true;").unwrap_err();
    assert!(err.contains("type mismatch"), "unexpected error: {}", err);

    let err = eval_source("1 / 0;").unwrap_err();
    assert!(err.contains("division by zero"), "unexpected error: {}", err);

    let err = eval_source("let = 5;").unwrap_err();
    assert!(!err.is_empty());
}
