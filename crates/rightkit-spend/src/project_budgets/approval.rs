//! An owner approval of one budget: bound to its exact facts when asked, and checked against them
//! again before the budget is approved.

use serde_json::{json, Value};

use super::{approval_bind, Result, Store};

impl Store {
    /// The bind and the summary the owner sees, for budget `id` as `shown`.
    fn approval_facts(
        &self,
        id: &str,
        shown: &Value,
        summary: &impl Fn(&str, &Value) -> String,
    ) -> (String, String) {
        let text = |key: &str| shown[key].as_str().unwrap_or("").to_string();
        let bind = approval_bind(
            self.config.approval_tool,
            id,
            &text("project"),
            &text("currency"),
            &text("limit"),
        );
        (bind, summary(id, shown))
    }

    /// Files the owner's approval of budget `id` with `file(tool, bind, summary)`, unless it is
    /// approved already. `summary` words what the owner sees from the id and the budget.
    pub fn approval_request(
        &mut self,
        id: &str,
        summary: impl Fn(&str, &Value) -> String,
        file: impl FnOnce(&str, &str, &str) -> Result<String>,
    ) -> Result<Value> {
        let shown = self.show(id)?;
        if shown["approved"] == true {
            return Ok(json!({"approved": true, "budget": shown}));
        }
        let (bind, summary) = self.approval_facts(id, &shown, &summary);
        let request = file(self.config.approval_tool, &bind, &summary)?;
        Ok(json!({"approved": false, "request": request, "summary": summary}))
    }

    /// Approves budget `id` once `take(tool, bind, request, summary)` has accepted the owner's
    /// answer to `request` for these exact facts.
    pub fn approval_commit(
        &mut self,
        id: &str,
        request: &str,
        summary: impl Fn(&str, &Value) -> String,
        take: impl FnOnce(&str, &str, &str, &str) -> Result<()>,
    ) -> Result<Value> {
        let shown = self.show(id)?;
        if shown["approved"] == true {
            return Ok(shown);
        }
        let (bind, summary) = self.approval_facts(id, &shown, &summary);
        take(self.config.approval_tool, &bind, request, &summary)?;
        self.approve(id, "owner-ui", &bind)
    }
}
