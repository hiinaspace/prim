//! The argument scanner `prim room` and its other subcommands share. It lives here so the session
//! reads a room daemon's arguments (state dir, resume id) with the daemon's own parser.

/// Tiny argument scanner shared by both subcommands: flags with values and booleans
/// are pulled out, the rest are positionals.
pub struct Args {
    pub positional: Vec<String>,
    pub flags: Vec<(String, Option<String>)>,
}

impl Args {
    /// `valued` lists the flags that take a value; every other `--x` is a boolean.
    pub fn parse(args: Vec<String>, valued: &[&str]) -> anyhow::Result<Args> {
        let mut positional = Vec::new();
        let mut flags = Vec::new();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            if let Some(name) = a.strip_prefix("--") {
                if let Some((n, v)) = name.split_once('=') {
                    flags.push((n.to_string(), Some(v.to_string())));
                } else if valued.contains(&name) {
                    let v = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--{name} needs a value"))?;
                    flags.push((name.to_string(), Some(v)));
                } else {
                    flags.push((name.to_string(), None));
                }
            } else {
                positional.push(a);
            }
        }
        Ok(Args { positional, flags })
    }

    pub fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|(n, _)| n == name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.as_deref())
    }

    pub fn values(&self, name: &str) -> Vec<&str> {
        self.flags
            .iter()
            .filter(|(n, _)| n == name)
            .filter_map(|(_, v)| v.as_deref())
            .collect()
    }
}
