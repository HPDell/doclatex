use std::cell::RefCell;
use std::io::{IsTerminal, Write};
use std::rc::Rc;
use std::time::{Duration, Instant};

const BAR_WIDTH: usize = 16;
const TERMINAL_REFRESH_INTERVAL: Duration = Duration::from_millis(100);
const LOG_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug)]
pub struct Progress {
    inner: Rc<RefCell<Inner>>,
}

#[derive(Debug)]
struct Inner {
    enabled: bool,
    interactive: bool,
    needs_newline: bool,
    stage: Option<Stage>,
}

#[derive(Debug)]
struct Stage {
    label: String,
    total: Option<usize>,
    unit: String,
    current: usize,
    last_render: Option<Instant>,
}

impl Progress {
    pub fn new(enabled: bool) -> Progress {
        Progress {
            inner: Rc::new(RefCell::new(Inner {
                enabled,
                interactive: enabled && std::io::stderr().is_terminal(),
                needs_newline: false,
                stage: None,
            })),
        }
    }

    pub fn begin(&self, label: &str, total: usize, unit: &str) {
        self.start(label, Some(total), unit);
    }

    pub fn begin_indeterminate(&self, label: &str, unit: &str) {
        self.start(label, None, unit);
    }

    fn start(&self, label: &str, total: Option<usize>, unit: &str) {
        self.finish();
        let mut inner = self.inner.borrow_mut();
        if !inner.enabled {
            return;
        }
        inner.stage = Some(Stage {
            label: label.to_string(),
            total,
            unit: unit.to_string(),
            current: 0,
            last_render: None,
        });
        render(&mut inner, true, false);
    }

    pub fn update(&self, current: usize) {
        let mut inner = self.inner.borrow_mut();
        let Some(stage) = inner.stage.as_mut() else {
            return;
        };
        if stage.current == current {
            return;
        }
        stage.current = current;
        render(&mut inner, false, false);
    }

    pub fn finish(&self) {
        let mut inner = self.inner.borrow_mut();
        let Some(stage) = inner.stage.as_mut() else {
            return;
        };
        if let Some(total) = stage.total {
            stage.current = total;
        }
        render(&mut inner, true, true);
        if inner.interactive && inner.needs_newline {
            eprintln!();
        }
        inner.needs_newline = false;
        inner.stage = None;
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        if Rc::strong_count(&self.inner) == 1 {
            self.finish();
        }
    }
}

fn render(inner: &mut Inner, force: bool, done: bool) {
    let now = Instant::now();
    let interval = if inner.interactive {
        TERMINAL_REFRESH_INTERVAL
    } else {
        LOG_REFRESH_INTERVAL
    };
    let Some(stage) = inner.stage.as_mut() else {
        return;
    };
    if !force
        && stage
            .last_render
            .is_some_and(|last| now.duration_since(last) < interval)
    {
        return;
    }
    let line = progress_line(&stage.label, stage.total, &stage.unit, stage.current, done);
    stage.last_render = Some(now);
    if inner.interactive {
        eprint!("\r\x1b[2K{line}");
        let _ = std::io::stderr().flush();
        inner.needs_newline = true;
    } else {
        eprintln!("{line}");
    }
}

fn progress_line(
    label: &str,
    total: Option<usize>,
    unit: &str,
    current: usize,
    done: bool,
) -> String {
    match total {
        Some(total) => {
            let current = current.min(total);
            let filled = if total == 0 {
                if done {
                    BAR_WIDTH
                } else {
                    0
                }
            } else {
                current * BAR_WIDTH / total
            };
            let bar = "=".repeat(filled) + &"-".repeat(BAR_WIDTH - filled);
            let percent = if total == 0 {
                if done {
                    100
                } else {
                    0
                }
            } else {
                current * 100 / total
            };
            format!("doclatex: {label} [{bar}] {percent:3}% ({current}/{total} {unit})")
        }
        None => {
            let bar = if done {
                "=".repeat(BAR_WIDTH)
            } else {
                let cycle = 2 * (BAR_WIDTH - 1);
                let position = current % cycle;
                let position = if position < BAR_WIDTH {
                    position
                } else {
                    cycle - position
                };
                let mut bar = "-".repeat(BAR_WIDTH).into_bytes();
                bar[position] = b'=';
                String::from_utf8(bar).unwrap()
            };
            let suffix = if done { ", done" } else { "" };
            format!("doclatex: {label} [{bar}] {current} {unit}{suffix}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{progress_line, BAR_WIDTH};

    #[test]
    fn formats_determinate_and_indeterminate_progress() {
        assert_eq!(
            progress_line("parsing", Some(200), "tokens", 100, false),
            "doclatex: parsing [========--------]  50% (100/200 tokens)"
        );
        assert_eq!(
            progress_line("parsing", Some(0), "tokens", 0, true),
            format!(
                "doclatex: parsing [{}] 100% (0/0 tokens)",
                "=".repeat(BAR_WIDTH)
            )
        );
        assert_eq!(
            progress_line("expanding", None, "tokens", 42, true),
            format!(
                "doclatex: expanding [{}] 42 tokens, done",
                "=".repeat(BAR_WIDTH)
            )
        );
    }
}
