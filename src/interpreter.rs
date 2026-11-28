
use crate::ast::{Expr, Program, Resolved, Stmt};
use crate::environment::Environment;
use crate::token::{Token, TokenType};
use crate::value::Value;

pub struct RuntimeError {
    pub line: usize,
    pub message: String,
}

enum Flow {
    Error(RuntimeError),
    Return(Value),
}

type Exec<T> = Result<T, Flow>;

pub const MAX_FRAMES: usize = 500;

pub fn interpret(program: &Program) -> Result<(), RuntimeError> {
    let mut env = Environment::new();

    for stmt in &program.stmts {
        match execute(stmt, &mut env, program) {
            Ok(()) => {}
            Err(Flow::Return(_)) => return Ok(()),
            Err(Flow::Error(e)) => return Err(e),
        }
    }

    Ok(())
}

fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Nil | Value::Bool(false))
}

fn execute(stmt: &Stmt, env: &mut Environment, program: &Program) -> Exec<()> {
    match stmt {
        Stmt::Expression(expr) => {
            evaluate(expr, env, program)?;
            Ok(())
        }

        Stmt::Print(expr) => {
            let value = evaluate(expr, env, program)?;
            println!("{}", value);
            Ok(())
        }

        Stmt::Var {
            name,
            initialiser,
            ..
        } => {
            let value = match initialiser {
                Some(expr) => evaluate(expr, env, program)?,
                None => Value::Nil,
            };

            env.declare(&name.lexeme, value);
            Ok(())
        }

        Stmt::Block { body, .. } => {
            env.push_scope();

            let mut result = Ok(());

            for statement in body {
                if let Err(flow) = execute(statement, env, program) {
                    result = Err(flow);
                    break;
                }
            }

            env.pop_scope();
            result
        }

        Stmt::If {
            condition,
            then_branch,
            else_branch,
        } => {
            let value = evaluate(condition, env, program)?;

            if truthy(&value) {
                execute(then_branch, env, program)
            } else if let Some(branch) = else_branch {
                execute(branch, env, program)
            } else {
                Ok(())
            }
        }

        Stmt::While { condition, body } => {
            loop {
                let value = evaluate(condition, env, program)?;

                if !truthy(&value) {
                    break;
                }

                execute(body, env, program)?;
            }

            Ok(())
        }

        Stmt::Function { index, name, .. } => {
            env.declare(
                name,
                Value::Function {
                    index: *index,
                    name: name.clone(),
                },
            );
            Ok(())
        }

        Stmt::Return(value) => {
            let result = match value {
                Some(expr) => evaluate(expr, env, program)?,
                None => Value::Nil,
            };

            Err(Flow::Return(result))
        }

        Stmt::Assert { expression, line } => {
            let value = evaluate(expression, env, program)?;

            if !truthy(&value) {
                return Err(err(*line, "Assertion failed."));
            }

            Ok(())
        }
    }
}

fn evaluate(expr: &Expr, env: &mut Environment, program: &Program) -> Exec<Value> {
    match expr {
        Expr::Literal { value, .. } => Ok(value.clone()),

        Expr::Grouping(inner) => evaluate(inner, env, program),

        Expr::Variable { name, at } => {
            let value = match at {
                Resolved::Global => env.get_global(&name.lexeme),
                Resolved::Local { depth, .. } => {
                    env.get_at(*depth, &name.lexeme)
                }
            };

            match value {
                Some(value) => Ok(value.clone()),
                None => Err(undefined(name)),
            }
        }

        Expr::Assign { name, value, at } => {
            let new_value = evaluate(value, env, program)?;

            let assigned = match at {
                Resolved::Global => {
                    env.assign_global(&name.lexeme, new_value.clone())
                }
                Resolved::Local { depth, .. } => {
                    env.assign_at(*depth, &name.lexeme, new_value.clone())
                }
            };

            if !assigned {
                return Err(undefined(name));
            }

            Ok(new_value)
        }

        Expr::Call {
            callee,
            paren,
            args,
        } => {
            let callee_value = evaluate(callee, env, program)?;

            let mut values = Vec::new();

            for argument in args {
                values.push(evaluate(argument, env, program)?);
            }

            match callee_value {
                Value::Function { index, .. } => {
                    call(index, values, paren.line, env, program)
                }
                _ => Err(err(paren.line, "This value is not a function.")),
            }
        }

        Expr::Unary { op, right } => {
            let value = evaluate(right, env, program)?;

            match op.kind {
                TokenType::Bang => {
                    Ok(Value::Bool(!truthy(&value)))
                }

                TokenType::Minus => match value {
                    Value::Number(number) => {
                        Ok(Value::Number(-number))
                    }
                    _ => Err(err(op.line, "Operand must be a number.")),
                },

                _ => unreachable!(),
            }
        }

        Expr::Logical { left, op, right } => {
            let left_value = evaluate(left, env, program)?;

            if op.kind == TokenType::Or {
                if truthy(&left_value) {
                    return Ok(left_value);
                }
            } else if !truthy(&left_value) {
                return Ok(left_value);
            }

            evaluate(right, env, program)
        }

        Expr::Binary { left, op, right } => {
            let left_value = evaluate(left, env, program)?;
            let right_value = evaluate(right, env, program)?;

            match op.kind {
                TokenType::Plus => {
                    match (left_value, right_value) {
                        (Value::Number(a), Value::Number(b)) => {
                            Ok(Value::Number(a + b))
                        }
                        (Value::Str(a), Value::Str(b)) => {
                            Ok(Value::Str(a + &b))
                        }
                        _ => Err(err(
                            op.line,
                            "Operands must be two numbers or two strings.",
                        )),
                    }
                }

                TokenType::Minus => {
                    arith(left_value, right_value, op.line, |a, b| a - b)
                }

                TokenType::Star => {
                    arith(left_value, right_value, op.line, |a, b| a * b)
                }

                TokenType::Slash => {
                    let (a, b) = numbers(left_value, right_value, op.line)?;

                    if b == 0.0 {
                        return Err(err(op.line, "Division by zero."));
                    }

                    Ok(Value::Number(a / b))
                }

                TokenType::Greater => {
                    compare(left_value, right_value, op.line, |a, b| a > b)
                }

                TokenType::GreaterEqual => {
                    compare(left_value, right_value, op.line, |a, b| a >= b)
                }

                TokenType::Less => {
                    compare(left_value, right_value, op.line, |a, b| a < b)
                }

                TokenType::LessEqual => {
                    compare(left_value, right_value, op.line, |a, b| a <= b)
                }

                TokenType::EqualEqual => {
                    Ok(Value::Bool(left_value == right_value))
                }

                TokenType::BangEqual => {
                    Ok(Value::Bool(left_value != right_value))
                }

                _ => unreachable!(),
            }
        }
    }
}

fn call(
    index: usize,
    args: Vec<Value>,
    line: usize,
    env: &mut Environment,
    program: &Program,
) -> Exec<Value> {
    let function = &program.functions[index];

    if args.len() != function.params.len() {
        return Err(err(
            line,
            &format!(
                "Expected {} arguments but got {}.",
                function.params.len(),
                args.len()
            ),
        ));
    }

    if env.frame_depth() >= MAX_FRAMES {
        return Err(err(line, "Stack overflow."));
    }

    env.push_frame();

    for (name, value) in function.params.iter().zip(args.into_iter()) {
        env.declare(name, value);
    }

    let mut result = Ok(Value::Nil);

    for stmt in &function.body {
        match execute(stmt, env, program) {
            Ok(()) => {}
            Err(Flow::Return(value)) => {
                result = Ok(value);
                break;
            }
            Err(Flow::Error(error)) => {
                result = Err(Flow::Error(error));
                break;
            }
        }
    }

    env.pop_frame();
    result
}

fn numbers(l: Value, r: Value, line: usize) -> Exec<(f64, f64)> {
    match (l, r) {
        (Value::Number(a), Value::Number(b)) => Ok((a, b)),
        _ => Err(err(line, "Operands must be numbers.")),
    }
}

fn arith(
    l: Value,
    r: Value,
    line: usize,
    f: fn(f64, f64) -> f64,
) -> Exec<Value> {
    let (a, b) = numbers(l, r, line)?;
    Ok(Value::Number(f(a, b)))
}

fn compare(
    l: Value,
    r: Value,
    line: usize,
    f: fn(f64, f64) -> bool,
) -> Exec<Value> {
    let (a, b) = numbers(l, r, line)?;
    Ok(Value::Bool(f(a, b)))
}

fn undefined(name: &Token) -> Flow {
    err(
        name.line,
        &format!("Variable '{}' is not defined.", name.lexeme),
    )
}

fn err(line: usize, message: &str) -> Flow {
    Flow::Error(RuntimeError {
        line,
        message: message.to_string(),
    })
}
