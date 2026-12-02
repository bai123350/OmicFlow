use super::MAX_REQUEST_BYTES;
use crate::research::pubmed::{abstract_within_bytes, ABSTRACT_GAP};
use serde_json::{json, Value};

#[derive(Clone, Copy)]
pub(crate) enum PaperMaterial<'a> {
    Supplied(&'a str),
    Pubmed {
        material: &'a str,
        abstract_start: usize,
    },
}

impl<'a> PaperMaterial<'a> {
    pub(crate) fn text(self) -> &'a str {
        match self {
            Self::Supplied(text) | Self::Pubmed { material: text, .. } => text,
        }
    }

    pub(super) fn context(self, focus: Option<&str>) -> ModelContext {
        let mut fields = json!({"material": self.text()});
        if let Some(focus) = focus {
            fields["request"] = focus.into();
        }
        let abstract_start = match self {
            Self::Supplied(_) => None,
            Self::Pubmed { abstract_start, .. } => Some(abstract_start),
        };
        ModelContext {
            fields,
            abstract_start,
        }
    }
}

pub(super) struct ModelContext {
    pub(super) fields: Value,
    abstract_start: Option<usize>,
}

impl From<Value> for ModelContext {
    fn from(fields: Value) -> Self {
        Self {
            fields,
            abstract_start: None,
        }
    }
}

impl ModelContext {
    pub(super) fn fit(
        mut self,
        build: impl Fn(&Value) -> Result<Value, String>,
    ) -> Result<Value, String> {
        const TOO_LARGE: &str = "模型上下文超过 32 KiB";
        let full = build(&self.fields)?;
        if full.to_string().len() <= MAX_REQUEST_BYTES {
            return Ok(full);
        }
        let start = self.abstract_start.ok_or(TOO_LARGE)?;
        let Value::String(material) = self.fields["material"].take() else {
            return Err(TOO_LARGE.into());
        };
        let (header, text) = material.split_at_checked(start).ok_or(TOO_LARGE)?;
        // Four bytes at each end can accommodate any original UTF-8 scalar.
        let mut min = ABSTRACT_GAP.len() + 8;
        let mut max = text.len().saturating_sub(1);
        let mut best = None;
        while min <= max {
            let budget = min + (max - min) / 2;
            let excerpt = abstract_within_bytes(text, budget);
            self.fields["material"] = format!("{header}{excerpt}").into();
            let body = build(&self.fields)?;
            if body.to_string().len() <= MAX_REQUEST_BYTES {
                best = Some(body);
                min = budget + 1;
            } else {
                max = budget - 1;
            }
        }
        best.ok_or_else(|| TOO_LARGE.to_owned())
    }
}
