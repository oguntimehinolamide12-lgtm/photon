//! AlloyScript CLI: `alloyscript [run <file> | check <file> | repl]`
//! With no arguments it starts the REPL (persistent environment).

use alloyscript::{Env, Interpreter, Lexer, Object, Parser};
use std::io::{BufRead, Write};

fn parse(source: &str) -> Result<alloyscript::Program, String> {
    Parser::new(Lexer::new(source)).parse_program()
}

fn run_source(interpreter: &mut Interpreter, source: &str, env: &Env) -> Result<Object, String> {
    let program = parse(source)?;
    interpreter.eval_program(&program, env)
}

fn drain_output(interpreter: &mut Interpreter, shown: &mut usize) {
    while *shown < interpreter.output.len() {
        println!("{}", interpreter.output[*shown]);
        *shown += 1;
    }
}

fn main() {
    // Parse/eval recursion must never overflow the host stack on hostile
    // or deeply nested input: run everything on a big-stack thread.
    let handle = std::thread::Builder::new()
        .name("alloyscript-cli".to_string())
        .stack_size(512 * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn CLI worker");
    if handle.join().is_err() {
        std::process::exit(70);
    }
}

fn real_main() {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(|s| s.as_str()).unwrap_or("repl");
    match command {
        "fmt" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: alloyscript fmt <file.as>");
                std::process::exit(2);
            };
            let source = read_file(file);
            match parse(&source) {
                Ok(program) => print!("{}", alloyscript::format::format_program(&program)),
                Err(e) => {
                    eprintln!("parse error in {}: {}", file, e);
                    std::process::exit(1);
                }
            }
        }
        "check" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: alloyscript check <file.as>");
                std::process::exit(2);
            };
            let source = read_file(file);
            match parse(&source) {
                Ok(_) => println!("ok: {} parses", file),
                Err(e) => {
                    eprintln!("parse error in {}: {}", file, e);
                    std::process::exit(1);
                }
            }
        }
        "run" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: alloyscript run <file.as>");
                std::process::exit(2);
            };
            let source = read_file(file);
            let mut interpreter = Interpreter::new();
            let shown = &mut 0;
            match run_source(&mut interpreter, &source, &Env::new()) {
                Ok(result) => {
                    drain_output(&mut interpreter, shown);
                    if result.to_string() != "null" {
                        println!("=> {}", result);
                    }
                }
                Err(e) => {
                    drain_output(&mut interpreter, shown);
                    eprintln!("error: {}", e);
                    std::process::exit(1);
                }
            }
        }
        _ => repl(),
    }
}

fn read_file(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| {
        eprintln!("cannot read {}: {}", path, e);
        std::process::exit(1);
    })
}

fn repl() {
    println!("AlloyScript REPL — persistent environment. Ctrl-C to exit.");
    let env = Env::new();
    let mut interpreter = Interpreter::new();
    let mut shown = 0usize;
    let stdin = std::io::stdin();
    loop {
        print!("> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match run_source(&mut interpreter, line, &env) {
            Ok(result) => {
                drain_output(&mut interpreter, &mut shown);
                if result.to_string() != "null" {
                    println!("=> {}", result);
                }
            }
            Err(e) => {
                drain_output(&mut interpreter, &mut shown);
                eprintln!("error: {}", e);
            }
        }
    }
}
