//! Functional check list and plain-text/JSON report formatting helpers.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Skip,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pass => "ok",
            Status::Fail => "FAIL",
            Status::Skip => "skip",
        }
    }
}

pub struct Check {
    pub name: String,
    pub status: Status,
    pub detail: String,
}

#[derive(Default)]
pub struct Checks {
    pub items: Vec<Check>,
}

impl Checks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check(&mut self, name: &str, ok: bool, detail: impl Into<String>) {
        let detail = detail.into();
        // Keep failure details readable in the terminal.
        let detail = if ok && detail.chars().count() > 160 {
            let short: String = detail.chars().take(160).collect();
            format!("{short}...")
        } else {
            detail
        };
        self.items.push(Check {
            name: name.to_string(),
            status: if ok { Status::Pass } else { Status::Fail },
            detail,
        });
    }

    pub fn skip(&mut self, name: &str, detail: impl Into<String>) {
        self.items.push(Check {
            name: name.to_string(),
            status: Status::Skip,
            detail: detail.into(),
        });
    }

    pub fn failed(&self) -> usize {
        self.items.iter().filter(|item| item.status == Status::Fail).count()
    }

    pub fn print(&self) {
        for item in &self.items {
            let detail = if item.detail.is_empty() {
                String::new()
            } else {
                format!(" - {}", item.detail)
            };
            println!("[{}] {}{}", item.status.as_str(), item.name, detail);
        }
    }
}
