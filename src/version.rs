use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ge,
    Le,
    Gt,
    Lt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionSpec {
    pub name: String,
    pub op: Option<CmpOp>,
    pub version: Option<String>,
}

impl VersionSpec {
    /// Parses specs like `"musl"`, `"musl=1.2.5"`, `"musl>=1.2.0"`, `"musl<2.0"`.
    pub fn parse(raw: &str) -> Self {
        let s = raw.trim();
        let operators = [
            (">=", CmpOp::Ge),
            ("<=", CmpOp::Le),
            ("=", CmpOp::Eq),
            (">", CmpOp::Gt),
            ("<", CmpOp::Lt),
        ];

        for (sym, op) in operators {
            if let Some((name, ver)) = s.split_once(sym) {
                return Self {
                    name: name.trim().to_string(),
                    op: Some(op),
                    version: Some(ver.trim().to_string()),
                };
            }
        }

        Self {
            name: s.to_string(),
            op: None,
            version: None,
        }
    }

    pub fn matches(&self, candidate: &str) -> bool {
        let (Some(op), Some(req)) = (self.op, self.version.as_deref()) else {
            return true;
        };
        let ord = compare_versions(candidate, req);
        match op {
            CmpOp::Eq => ord == Ordering::Equal,
            CmpOp::Ge => ord != Ordering::Less,
            CmpOp::Le => ord != Ordering::Greater,
            CmpOp::Gt => ord == Ordering::Greater,
            CmpOp::Lt => ord == Ordering::Less,
        }
    }
}

/// Compares version strings numerically by dot/hyphen/underscore-separated parts.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts_a: Vec<&str> = a.split(['.', '-', '_']).collect();
    let parts_b: Vec<&str> = b.split(['.', '-', '_']).collect();
    let max_len = parts_a.len().max(parts_b.len());

    for i in 0..max_len {
        let pa = parts_a.get(i).copied().unwrap_or("0");
        let pb = parts_b.get(i).copied().unwrap_or("0");
        let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            _ => pa.cmp(pb),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}
