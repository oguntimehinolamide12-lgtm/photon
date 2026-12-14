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
fn syntax_round2_operators_and_control() {
    // null literal + null-coalescing + ternary.
    assert_eq!(eval_display("null;"), "null");
    eval_int("let x = null; (x ?? 41) + 1;", 42);
    eval_int("let x = 7; x ?? 41;", 7);
    assert_eq!(eval_display("true ? \"yes\" : \"no\";"), "yes");
    assert_eq!(eval_display("1 > 2 ? \"yes\" : \"no\";"), "no");
    // Word operators.
    assert_eq!(eval_display("true and false;"), "false");
    assert_eq!(eval_display("false or true;"), "true");
    assert_eq!(eval_display("not false;"), "true");
    // else-if chains.
    eval_int(
        "let x = 2; if (x == 1) { 10 } else if (x == 2) { 20 } else { 30 };",
        20,
    );
    eval_int(
        "let x = 9; if (x == 1) { 10 } else if (x == 2) { 20 } else { 30 };",
        30,
    );
    // Compound assignment + ++/-- (pre and post).
    eval_int("let x = 10; x += 5; x -= 3; x *= 2; x /= 4; x;", 6);
    eval_int("let x = 5; let old = x++; old * 100 + x;", 506);
    eval_int("let x = 5; ++x;", 6);
    eval_int("let x = 5; --x;", 4);
    eval_int("let x = 5; x--; x;", 4);
    // loop { } with break.
    eval_int("let n = 0; loop { n += 1; if (n >= 4) { break; } }; n;", 4);
}

#[test]
fn bitwise_and_power() {
    eval_int("12 & 10;", 8);
    eval_int("12 | 10;", 14);
    eval_int("12 ^ 10;", 6);
    eval_int("~5;", -6);
    eval_int("1 << 10;", 1024);
    eval_int("256 >> 4;", 16);
    eval_int("2 ** 10;", 1024);
    eval_int("2 ** 3 ** 2;", 512); // right-associative
    eval_int("-2 ** 2;", -4); // unary binds looser than **
    eval_int("(-2) ** 2;", 4);
    assert_eq!(eval_display("2.0 ** 0.5 > 1.41;"), "true");
    assert!(eval_source("1 << 64;").is_err());
    assert!(eval_source("1.5 & 2;").is_err());
}

#[test]
fn literals_and_comments_round2() {
    // Block comments, backtick and single-quoted strings.
    eval_int("let x = /* multi\nline */ 41 + 1; x;", 42);
    assert_eq!(eval_display("`tpl ${1 + 1}`;"), "tpl 2");
    assert_eq!(eval_display("'single';"), "single");
    assert_eq!(eval_display("'it\\'s';"), "it's");
    // \x and \u escapes.
    assert_eq!(eval_display("\"\\x41\\x42\";"), "AB");
    assert_eq!(eval_display("\"\\u{41}BC\";"), "ABC");
    assert_eq!(eval_display("\"\\u0041\";"), "A");
    // Underscore separators and radix literals.
    eval_int("1_000 + 0b1010 + 0o17;", 1025);
    // Record shorthand + quoted keys + trailing commas everywhere.
    assert_eq!(eval_display("let a = 1; let b = 2; {a, b};"), "{a: 1, b: 2}");
    eval_int("let r = {\"my key\": 7,}; r[\"my key\"];", 7);
    eval_int("[1, 2, 3,][2];", 3);
    eval_int("len([1, 2,]);", 2);
}

#[test]
fn destructuring_and_match() {
    eval_int("let [a, b] = [3, 4]; a * 10 + b;", 34);
    eval_int("let [head, ...tail] = [1, 2, 3, 4]; head * 100 + len(tail);", 103);
    eval_int("let {x, y: z} = {x: 5, y: 6}; x * 10 + z;", 56);
    eval_int("let {x, ...rest} = {x: 1, y: 2, z: 3}; len(rest);", 2);
    eval_int("let {a, b} = {a: 1, b: 2}; a + b;", 3);
    // Destructuring assignment (no let).
    eval_int("let a = 0; let b = 0; [a, b] = [7, 8]; a * 10 + b;", 78);
    eval_int("let x = 0; let y = 0; {x, y} = {x: 3, y: 4}; x * 10 + y;", 34);
    // Literal pattern in let must match.
    assert!(eval_source("let [1, x] = [2, 9];").is_err());
    eval_int("let [1, x] = [1, 9]; x;", 9);

    // match: literals, bindings, guards, array/record patterns, wildcard.
    assert_eq!(eval_display("match (3) { 1 => \"one\", 3 => \"three\", _ => \"other\" };"), "three");
    assert_eq!(eval_display("match (9) { 1 => \"one\", _ => \"other\" };"), "other");
    eval_int("match (5) { n when n > 3 => n * 2, _ => 0 };", 10);
    eval_int("match ([1, 2]) { [a, b] => a + b, _ => 0 };", 3);
    eval_int("match ({v: 42}) { {v: n} => n, _ => 0 };", 42);
    assert_eq!(eval_display("match (\"go\") { \"go\" => 1, _ => 0 };"), "1");
    assert_eq!(eval_display("match (null) { null => \"nil\", _ => \"val\" };"), "nil");
    let err = eval_source("match (5) { 1 => \"one\" };").unwrap_err();
    assert!(err.contains("non-exhaustive"), "unexpected error: {}", err);
}

#[test]
fn functions_round2() {
    // Defaults (may reference earlier params) + variadic rest.
    eval_int("let f = fn(a, b = a * 2) { a + b; }; f(3);", 9);
    eval_int("let f = fn(a, b = 10) { a + b; }; f(1, 2);", 3);
    eval_int("let f = fn(...xs) { len(xs); }; f(1, 2, 3);", 3);
    eval_int("let f = fn(a, ...xs) { a + len(xs); }; f(10, 1, 2);", 12);
    // Arrow bodies.
    eval_int("let f = fn(x) => x * 3; f(7);", 21);
    eval_int("map([1, 2], fn(x) => x + 1)[1];", 3);
    // Spread into calls and array literals.
    eval_int("let add3 = fn(a, b, c) { a + b + c; }; add3(...[1, 2, 3]);", 6);
    assert_eq!(eval_display("[0, ...[1, 2], 3];"), "[0, 1, 2, 3]");
    assert_eq!(eval_display("[...\"ab\"];"), "[a, b]");
    // Arity errors still say so.
    let err = eval_source("let f = fn(a, b) { a }; f(1);").unwrap_err();
    assert!(err.contains("wrong number of arguments"), "unexpected: {}", err);
    let err = eval_source("let f = fn(a, b = 1) { a }; f();").unwrap_err();
    assert!(err.contains("wrong number of arguments"), "unexpected: {}", err);
    // Non-default after default is a parse error.
    assert!(eval_source("let f = fn(a = 1, b) { a };").is_err());
}

#[test]
fn assignment_paths_and_equality() {
    // Nested index/member assignment through variables.
    eval_int("let a = [[1, 2], [3, 4]]; a[1][0] = 99; a[1][0];", 99);
    eval_int("let r = {sub: {n: 1}}; r.sub.n = 42; r.sub.n;", 42);
    eval_int("let r = {n: 1}; r.n += 9; r.n;", 10);
    eval_int("let a = [5]; a[0]++; a[0];", 6);
    eval_int("let r = {items: [0]}; r.items[0] = 7; r.items[0];", 7);
    // Deep equality.
    assert_eq!(eval_display("[1, [2, 3]] == [1, [2, 3]];"), "true");
    assert_eq!(eval_display("[1, 2] == [1, 3];"), "false");
    assert_eq!(eval_display("{a: 1, b: [2]} == {b: [2], a: 1};"), "true");
    assert_eq!(eval_display("1 == 1.0;"), "true");
    assert_eq!(eval_display("null == null;"), "true");
    assert_eq!(eval_display("null == 0;"), "false");
    // String ordering + membership operator.
    assert_eq!(eval_display("\"apple\" < \"banana\";"), "true");
    assert_eq!(eval_display("\"b\" >= \"a\";"), "true");
    assert_eq!(eval_display("3 in [1, 2, 3];"), "true");
    assert_eq!(eval_display("9 in [1, 2, 3];"), "false");
    assert_eq!(eval_display("\"ell\" in \"hello\";"), "true");
    assert_eq!(eval_display("\"x\" in {x: 1};"), "true");
    assert_eq!(eval_display("\"y\" in {x: 1};"), "false");
    // Optional member on null.
    assert_eq!(eval_display("let r = null; r?.field;"), "null");
    assert_eq!(eval_display("let r = {field: 8}; r?.field;"), "8");
}

#[test]
fn for_loops_round2() {
    eval_int("let s = 0; for (i, v in [10, 20, 30]) { s += i * v; }; s;", 80);
    assert_eq!(eval_display("let s = \"\"; for (k in {b: 1, a: 2}) { s += k; }; s;"), "ab");
    eval_int("let s = 0; for (i in 4) { s += i; }; s;", 6);
}

#[test]
fn stdlib_format_and_parse() {
    assert_eq!(eval_display("format(\"%s=%d\", \"n\", 42);"), "n=42");
    assert_eq!(eval_display("format(\"%.2f\", 3.14159);"), "3.14");
    assert_eq!(eval_display("format(\"%05d\", 42);"), "00042");
    assert_eq!(eval_display("format(\"%-6s|\", \"ab\");"), "ab    |");
    assert_eq!(eval_display("format(\"%x\", 255);"), "ff");
    assert_eq!(eval_display("format(\"100%%\");"), "100%");
    assert_eq!(eval_display("fmt(\"%s\", true);"), "true");
    assert!(eval_source("format(\"%d\");").is_err());
    assert!(eval_source("format(\"%q\", 1);").is_err());

    eval_int("parse_int(\"42\");", 42);
    eval_int("parse_int(\"ff\", 16);", 255);
    eval_int("parse_int(\"-101\", 2);", -5);
    assert!(eval_source("parse_int(\"nope\");").is_err());
    assert_eq!(eval_display("parse_float(\"2.5\");"), "2.5");
    eval_int("int(2.9);", 2);
    eval_int("int(\"17\");", 17);
    assert_eq!(eval_display("float(2);"), "2");
    assert_eq!(eval_display("bool(0);"), "true"); // only false/null are falsy
    assert_eq!(eval_display("bool(null);"), "false");
}

#[test]
fn stdlib_math_and_predicates() {
    assert_eq!(eval_display("log(exp(1)) > 0.99;"), "true");
    assert_eq!(eval_display("format(\"%.2f\", log(100, 10));"), "2.00");
    assert_eq!(eval_display("hypot(3, 4);"), "5");
    assert_eq!(eval_display("atan2(1, 1) > 0.78;"), "true");
    eval_int("clamp(15, 0, 10);", 10);
    eval_int("clamp(-3, 0, 10);", 0);
    eval_int("sign(-42);", -1);
    assert_eq!(eval_display("is_nan(1.5);"), "false");
    assert_eq!(eval_display("is_finite(1.5);"), "true");
    assert_eq!(eval_display("is_int(1);"), "true");
    assert_eq!(eval_display("is_float(1);"), "false");
    assert_eq!(eval_display("is_number(1.5);"), "true");
    assert_eq!(eval_display("is_string(\"x\");"), "true");
    assert_eq!(eval_display("is_array([]);"), "true");
    assert_eq!(eval_display("is_record({});"), "true");
    assert_eq!(eval_display("is_null(null);"), "true");
    assert_eq!(eval_display("is_function(fn() { 1 });"), "true");
    assert!(eval_source("log(0);").is_err());
}

#[test]
fn stdlib_strings_and_encoding() {
    assert_eq!(eval_display("pad_start(\"7\", 3, \"0\");"), "007");
    assert_eq!(eval_display("pad_end(\"ab\", 4);"), "ab  ");
    assert_eq!(eval_display("trim_start(\"  x  \");"), "x  ");
    assert_eq!(eval_display("trim_end(\"  x  \");"), "  x");
    assert_eq!(eval_display("capitalize(\"hello\");"), "Hello");
    assert_eq!(eval_display("title_case(\"hello WORLD\");"), "Hello World");
    assert_eq!(eval_display("lines(\"a\\nb\\n\");"), "[a, b]");
    assert_eq!(eval_display("words(\"  a  b c \");"), "[a, b, c]");
    assert_eq!(eval_display("char(65);"), "A");
    // hex / base64 / url round-trips.
    assert_eq!(eval_display("hex_encode(\"AB\");"), "4142");
    assert_eq!(eval_display("hex_decode(\"4142\");"), "AB");
    assert_eq!(eval_display("base64_encode(\"hello\");"), "aGVsbG8=");
    assert_eq!(eval_display("base64_decode(\"aGVsbG8=\");"), "hello");
    assert_eq!(eval_display("base64_decode(base64_encode(\"photon!\"));"), "photon!");
    assert_eq!(eval_display("url_encode(\"a b&c\");"), "a%20b%26c");
    assert_eq!(eval_display("url_decode(\"a%20b%26c\");"), "a b&c");
    assert_eq!(eval_display("url_decode(\"a+b\");"), "a b");
    assert!(eval_source("base64_decode(\"!!!\");").is_err());
    assert!(eval_source("hex_decode(\"123\");").is_err());
}

#[test]
fn stdlib_collections() {
    assert_eq!(eval_display("push([1, 2], 3);"), "[1, 2, 3]");
    assert_eq!(eval_display("append([1], 2);"), "[1, 2]");
    assert_eq!(eval_display("insert([1, 3], 1, 2);"), "[1, 2, 3]");
    assert_eq!(eval_display("remove_at([1, 2, 3], 1);"), "[1, 3]");
    assert_eq!(eval_display("remove([1, 2, 2, 3], 2);"), "[1, 2, 3]");
    eval_int("first([9, 8]);", 9);
    eval_int("last([9, 8]);", 8);
    assert_eq!(eval_display("first([]);"), "null");
    assert_eq!(eval_display("take([1, 2, 3], 2);"), "[1, 2]");
    assert_eq!(eval_display("drop([1, 2, 3], 2);"), "[3]");
    assert_eq!(eval_display("take(\"hello\", 2);"), "he");
    assert_eq!(eval_display("chunk([1, 2, 3, 4, 5], 2);"), "[[1, 2], [3, 4], [5]]");
    assert_eq!(eval_display("flatten([[1, [2]], 3]);"), "[1, 2, 3]");
    assert_eq!(eval_display("unique([1, 2, 1, 3, 2]);"), "[1, 2, 3]");
    assert_eq!(eval_display("zip([1, 2], [\"a\", \"b\"]);"), "[[1, a], [2, b]]");
    assert_eq!(eval_display("enumerate([\"x\", \"y\"]);"), "[[0, x], [1, y]]");
    eval_int("sum([1, 2, 3, 4]);", 10);
    assert_eq!(eval_display("sum([1.5, 2]);"), "3.5");
    eval_int("product([2, 3, 4]);", 24);
    assert_eq!(eval_display("sort([3, 1, 2]);"), "[1, 2, 3]");
    assert_eq!(eval_display("sorted([\"b\", \"a\"]);"), "[a, b]");
    assert_eq!(eval_display("sort_by([\"bb\", \"a\", \"ccc\"], fn(s) { len(s) });"), "[a, bb, ccc]");
    assert_eq!(eval_display("group_by([1, 2, 3, 4], fn(n) { n % 2 });"), "{0: [2, 4], 1: [1, 3]}");
    assert_eq!(eval_display("any([0, \"\", null]);"), "true"); // 0 and "" are truthy
    assert_eq!(eval_display("any([null, false]);"), "false");
    assert_eq!(eval_display("all([1, 2], fn(n) { n > 0 });"), "true");
    eval_int("find([5, 12, 8], fn(n) { n > 10 });", 12);
    assert_eq!(eval_display("find([1, 2], fn(n) { n > 10 });"), "null");
    eval_int("find_index([5, 12, 8], fn(n) { n > 10 });", 1);
    eval_int("count([1, 2, 3, 4], fn(n) { n % 2 == 0 });", 2);
    eval_int("count([\"a\", \"b\", \"a\"], \"a\");", 2);
    eval_int("min([3, 1, 2]);", 1);
    eval_int("max([3, 1, 2]);", 3);
    assert_eq!(eval_display("reverse([1, 2, 3]);"), "[3, 2, 1]");
    eval_int("len({a: 1, b: 2, c: 3});", 3);
}

#[test]
fn stdlib_records() {
    assert_eq!(eval_display("merge({a: 1}, {a: 2, b: 3});"), "{a: 2, b: 3}");
    eval_int("get({a: 9}, \"a\");", 9);
    assert_eq!(eval_display("get({a: 9}, \"zz\");"), "null");
    eval_int("get({a: 9}, \"zz\", 77);", 77);
    eval_int("get([10, 20], 1);", 20);
    assert_eq!(eval_display("pick({a: 1, b: 2, c: 3}, [\"a\", \"c\"]);"), "{a: 1, c: 3}");
    assert_eq!(eval_display("omit({a: 1, b: 2, c: 3}, [\"b\"]);"), "{a: 1, c: 3}");
    assert_eq!(eval_display("entries({b: 2, a: 1});"), "[[a, 1], [b, 2]]");
    assert_eq!(eval_display("from_entries([[\"x\", 1], [\"y\", 2]]);"), "{x: 1, y: 2}");
    assert_eq!(eval_display("invert({a: \"x\", b: \"y\"});"), "{x: a, y: b}");
}

#[test]
fn stdlib_random_hash_throw() {
    // Deterministic RNG: two fresh interpreters, same seed, same draws.
    let first = eval_display("seed_random(42); [random_int(1000), random_int(1000), random()];");
    let second = eval_display("seed_random(42); [random_int(1000), random_int(1000), random()];");
    assert_eq!(first, second);
    let other = eval_display("seed_random(7); random_int(1000);");
    assert_ne!(first, format!("[{}, {}, {}]", other, other, other));
    eval_int("seed_random(1); let r = random_int(1, 1); r;", 1);
    assert_eq!(
        eval_display("seed_random(3); let c = random_choice([\"only\"]); c;"),
        "only"
    );
    assert!(eval_source("random_int(0);").is_err());
    assert!(eval_source("random_choice([]);").is_err());
    // Hash is stable and value-sensitive.
    assert_eq!(eval_display("hash(\"photon\");"), eval_display("hash(\"photon\");"));
    assert_ne!(eval_display("hash(\"photon\");"), eval_display("hash(\"alloy\");"));
    assert_eq!(eval_display("hash([1, 2]);"), eval_display("hash([1, 2]);"));
    // throw is catchable; assert takes any truthy value.
    assert_eq!(
        eval_display("let m = \"\"; try { throw(\"boom\"); } catch (e) { m = e; }; contains(m, \"boom\");"),
        "true"
    );
    assert_eq!(eval_display("try { fail(\"bad\"); } catch (e) { contains(e, \"bad\"); };"), "true");
    assert_eq!(eval_display("assert(1);"), "null");
    assert!(eval_source("assert(0 == 1, \"math broke\");").unwrap_err().contains("math broke"));
    assert!(eval_display("now_ms()") != "0");
}

#[test]
fn formatter_roundtrip_new_syntax() {
    use alloyscript::{format::format_program, Lexer, Parser};
    let sources = [
        "let x = null; let y = x ?? 41; y += 1; y++; ++y; y;",
        "let t = 1 > 2 ? \"a\" : \"b\"; t;",
        "let f = fn(a, b = a * 2, ...rest) => a + b + len(rest); f(3);",
        "let [head, ...tail] = [1, 2, 3]; let {x, y: z} = {x: 4, y: 5}; head + len(tail) + x + z;",
        "let r = {n: 1}; r.n += 9; r?.n;",
        "let a = [1, 2]; a[0] = 99; [0, ...a];",
        "match (3) { 1 => \"one\", n when n > 2 => \"big\", _ => \"other\" };",
        "let x = 2; if (x == 1) { 10 } else if (x == 2) { 20 } else { 30 };",
        "let n = 0; loop { n += 1; if (n >= 3) { break; } }; n;",
        "let s = 0; for (i, v in [10, 20]) { s += v + i; }; s;",
        "let r = {\"my key\": 7}; r[\"my key\"] + (null == null ? 1 : 0) + 2 ** 3;",
        "let a = 0; let b = 0; [a, b] = [7, 8]; a + b;",
    ];
    for source in sources {
        let program = Parser::new(Lexer::new(source)).parse_program().unwrap();
        let formatted = format_program(&program);
        let reparsed = Parser::new(Lexer::new(&formatted))
            .parse_program()
            .unwrap_or_else(|e| panic!("reparse failed for {:?} -> {:?}: {}", source, formatted, e));
        let reformatted = format_program(&reparsed);
        assert_eq!(formatted, reformatted, "not idempotent for {:?}", source);
        let (result_a, _) = eval_source(source).unwrap();
        let (result_b, _) = eval_source(&formatted).unwrap();
        assert_eq!(
            result_a.to_string(),
            result_b.to_string(),
            "formatted program changed semantics: {:?} -> {:?}",
            source,
            formatted
        );
    }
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

#[test]
fn integer_overflow_is_an_error_not_a_wrap_or_panic() {
    // Boundary values themselves are fine.
    eval_int("9223372036854775807;", i64::MAX);
    eval_int("-9223372036854775807 - 1;", i64::MIN);
    // Every overflowing operator errors cleanly (and identically in
    // debug/release — a wrap in release or a panic in debug is a bug).
    for source in [
        "9223372036854775807 + 1;",
        "-9223372036854775807 - 2;",
        "3037000500 * 3037000500;",
        "let m = -9223372036854775807 - 1; m / -1;",
        "let m = -9223372036854775807 - 1; m % -1;",
        "let m = -9223372036854775807 - 1; -m;",
        "9223372036854775807 + 1; unreachable();",
    ] {
        let err = eval_source(source).unwrap_err();
        assert!(err.contains("integer overflow"), "source: {} err: {}", source, err);
    }
    // Errors are catchable like any other runtime error.
    eval_int("try { 9223372036854775807 + 1; } catch (e) { 7 };", 7);
    // Huge exponents fall back to float instead of wrapping the u32 cast.
    assert_ne!(eval_display("2 ** 4294967296;"), "1");
}

#[test]
fn out_of_range_number_literals_are_parse_errors() {
    for source in [
        "9223372036854775808;",
        "99999999999999999999999999;",
        "0xFFFFFFFFFFFFFFFFFF;",
        "1e;",
    ] {
        let err = eval_source(source).unwrap_err();
        assert!(err.contains("number literal"), "source: {} err: {}", source, err);
    }
    // Largest valid literals of each form nearby still work.
    eval_int("0x7FFFFFFFFFFFFFFF;", i64::MAX);
    eval_int("0b1111111111;", 1023);
}
