//! Model sheet layout. Presentation only, so the visible text is testable.
//!
//! Sections read: the current route, up to four recent routes from this
//! device, then one section per provider with usable routes. The current
//! provider is never identified by its exact name, because a server can
//! report `Claude` while its routes say `Anthropic`.

use crate::labels::{pretty_model, pretty_provider};
use jcode_mobile_core::jcode_sdk::ModelRouteInfo;
use jcode_mobile_core::routes::{method_label, route_spec};

/// Recent routes the sheet keeps between sections.
pub(super) const RECENT_LIMIT: usize = 4;

pub(super) struct Row {
    pub(super) id: (&'static str, usize),
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) selected: bool,
    pub(super) available: bool,
    /// `set_model` spec for a tap, `None` when the row cannot be picked.
    pub(super) spec: Option<String>,
}

pub(super) struct Section {
    pub(super) title: String,
    pub(super) rows: Vec<Row>,
}

pub(super) struct Sheet {
    pub(super) sections: Vec<Section>,
    /// Matched routes the server cannot serve right now.
    pub(super) hidden: usize,
}

/// One identity for a provider: `Claude`, `claude-oauth` and `Anthropic`
/// describe the same account pool.
pub(super) fn provider_key(name: &str) -> String {
    pretty_provider(name).to_lowercase()
}

pub(super) fn same_provider(a: &str, b: &str) -> bool {
    provider_key(a) == provider_key(b)
}

/// Section title: the login the model comes from, not the API vendor name.
fn section_label(name: &str) -> String {
    let pretty = pretty_provider(name);
    match pretty.as_str() {
        "" => "Other".to_string(),
        "Anthropic" => "Claude".to_string(),
        other => other.to_string(),
    }
}

/// Claude, OpenCode Go, DeepSeek, then the rest. The running provider comes
/// first among the rest so a tap near the top stays on the same account.
fn section_rank(label: &str, current: &str) -> (u8, String) {
    let key = label.to_lowercase();
    let fixed = match key.as_str() {
        "claude" | "anthropic" => Some(0),
        "opencode go" | "opencode-go" | "opencode" => Some(1),
        "deepseek" => Some(2),
        _ => None,
    };
    let order = fixed.unwrap_or_else(|| if !current.is_empty() && same_provider(label, current) { 3 } else { 4 });
    (order, key)
}

/// Newest model first inside a section: `claude-opus-5-6` before `4-8`.
fn recency(model: &str) -> (Vec<u32>, u32) {
    let lower = model.trim().to_ascii_lowercase();
    let mut numbers: Vec<u32> = Vec::new();
    let mut date = 0u32;
    for (index, part) in lower.split(['-', '_', '.', '/', ':']).enumerate() {
        if part.len() == 8 && part.chars().all(|c| c.is_ascii_digit()) && index > 1 {
            date = part.parse().unwrap_or(0);
        } else if index > 0 && part.chars().all(|c| c.is_ascii_digit()) && numbers.len() < 2 {
            numbers.push(part.parse().unwrap_or(0));
        }
    }
    (numbers, date)
}

fn newer_first(a: &ModelRouteInfo, b: &ModelRouteInfo) -> std::cmp::Ordering {
    recency(&b.model).cmp(&recency(&a.model)).then_with(|| a.model.cmp(&b.model))
}

fn detail_of(route: &ModelRouteInfo) -> String {
    let reason = route.detail.trim();
    if !route.available && !reason.is_empty() {
        return reason.to_string();
    }
    // A pinned account reads `subscription · work`: the login type, then the
    // account name the route carries after its first `@`.
    let account = route
        .api_method
        .split_once('@')
        .map(|(_, label)| label.trim())
        .filter(|label| !label.is_empty() && !label.contains([':', '@']));
    [method_label(route), account.unwrap_or("")]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// True when the route logs in the way the session says it does.
fn method_fits(route: &ModelRouteInfo, auth: Option<&str>) -> bool {
    let Some(auth) = auth.map(str::trim).filter(|a| !a.is_empty()) else { return false };
    let api_key = auth.eq_ignore_ascii_case("api_key") || auth.eq_ignore_ascii_case("api-key");
    match method_label(route) {
        "API key" => api_key,
        "subscription" => auth.eq_ignore_ascii_case("oauth"),
        _ => false,
    }
}

/// A browser-only login (`chatgpt-web`) cannot serve a session, so the sheet
/// never offers it, not even from Recent.
pub(super) fn web_only(route: &ModelRouteInfo) -> bool {
    let tokens = |text: &str| -> Vec<String> {
        text.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_owned)
            .collect()
    };
    tokens(&route.api_method).iter().any(|t| t == "web")
        || tokens(&route.provider).iter().any(|t| t == "web")
        || tokens(&route.model).iter().any(|t| t == "web")
}

/// The server can serve the route now and it does not need a browser.
fn usable(route: &ModelRouteInfo) -> bool {
    route.available && !web_only(route)
}

fn route_row(id: (&'static str, usize), route: &ModelRouteInfo, selected: bool) -> Row {
    Row {
        id,
        title: pretty_model(Some(&route.model)),
        detail: detail_of(route),
        selected,
        available: usable(route),
        spec: usable(route).then(|| route_spec(route)),
    }
}

pub(super) fn build(
    routes: &[ModelRouteInfo],
    available_models: &[String],
    current_model: &str,
    current_provider: &str,
    auth_method: Option<&str>,
    recent: &[String],
    filter: &str,
    show_unavailable: bool,
) -> Sheet {
    let filter = filter.trim().to_lowercase();
    if routes.is_empty() {
        // Older servers send bare model names only.
        let rows: Vec<Row> = available_models
            .iter()
            .enumerate()
            .filter(|(_, m)| filter.is_empty() || m.to_lowercase().contains(&filter))
            .map(|(i, m)| Row {
                id: ("bare", i),
                title: pretty_model(Some(m)),
                detail: String::new(),
                selected: *m == current_model,
                available: true,
                spec: Some(m.clone()),
            })
            .collect();
        let sections = if rows.is_empty() {
            vec![]
        } else {
            vec![Section { title: String::new(), rows }]
        };
        return Sheet { sections, hidden: 0 };
    }
    let named_provider = !current_provider.trim().is_empty();
    let is_current = |r: &ModelRouteInfo| {
        !current_model.is_empty()
            && r.model == current_model
            && (!named_provider || same_provider(&r.provider, current_provider))
    };
    // One model can be listed on several credentials. The session's own login
    // type wins, and a route the server can serve wins over one it cannot.
    let score = |index: usize| {
        let route = &routes[index];
        (method_fits(route, auth_method) as u8, usable(route) as u8)
    };
    let matches_filter = |r: &ModelRouteInfo| {
        filter.is_empty()
            || r.model.to_lowercase().contains(&filter)
            || section_label(&r.provider).to_lowercase().contains(&filter)
            || method_label(r).to_lowercase().contains(&filter)
    };
    let mut sections: Vec<Section> = Vec::new();
    let mut shown: Vec<usize> = Vec::new();

    let mut current: Option<usize> = None;
    for (index, route) in routes.iter().enumerate() {
        if !is_current(route) || !matches_filter(route) {
            continue;
        }
        if current.is_none_or(|best| score(index) > score(best)) {
            current = Some(index);
        }
    }
    if let Some(index) = current {
        shown.push(index);
        sections.push(Section {
            title: "Current".into(),
            rows: vec![route_row(("route", index), &routes[index], true)],
        });
    }
    let mut recent_rows: Vec<Row> = Vec::new();
    for spec in recent {
        if recent_rows.len() >= RECENT_LIMIT {
            break;
        }
        // A recent route the server cannot serve now stays out of the sheet.
        let Some((index, route)) = routes
            .iter()
            .enumerate()
            .find(|(i, r)| {
                !shown.contains(i)
                    && usable(r)
                    && route_spec(r) == *spec
                    && matches_filter(r)
            })
        else {
            continue;
        };
        shown.push(index);
        recent_rows.push(route_row(("route", index), route, false));
    }
    if !recent_rows.is_empty() {
        sections.push(Section { title: "Recent".into(), rows: recent_rows });
    }

    let mut providers: Vec<String> = Vec::new();
    for r in routes.iter() {
        if !providers.iter().any(|p| same_provider(p, &r.provider)) {
            providers.push(r.provider.clone());
        }
    }
    let mut ordered: Vec<(String, String)> = providers
        .into_iter()
        .map(|p| {
            let label = section_label(&p);
            let rank = section_rank(&label, current_provider);
            (p, format!("{}{}", rank.0, rank.1))
        })
        .collect();
    ordered.sort_by(|a, b| a.1.cmp(&b.1));
    let providers: Vec<String> = ordered.into_iter().map(|(p, _)| p).collect();

    let mut hidden = 0usize;
    for provider in providers {
        let members: Vec<usize> = (0..routes.len())
            .filter(|&i| {
                !shown.contains(&i)
                    && same_provider(&routes[i].provider, &provider)
                    && matches_filter(&routes[i])
            })
            .collect();
        let mut serve: Vec<usize> = members.iter().copied().filter(|&i| usable(&routes[i])).collect();
        let mut unusable: Vec<usize> = members.iter().copied().filter(|&i| !usable(&routes[i])).collect();
        // A section earns its header with a route the server can serve now.
        // The toggle lists a section that has nothing to serve, never by itself.
        if serve.is_empty() && (!show_unavailable || unusable.is_empty()) {
            hidden += members.len();
            continue;
        }
        serve.sort_by(|&a, &b| newer_first(&routes[a], &routes[b]));
        let mut rows: Vec<Row> = serve
            .iter()
            .map(|&i| route_row(("route", i), &routes[i], false))
            .collect();
        if show_unavailable {
            unusable.sort_by(|&a, &b| newer_first(&routes[a], &routes[b]));
            rows.extend(unusable.iter().map(|&i| Row {
                spec: None,
                ..route_row(("route", i), &routes[i], false)
            }));
        } else {
            hidden += unusable.len();
        }
        sections.push(Section { title: section_label(&provider), rows });
    }
    Sheet { sections, hidden }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routes() -> Vec<ModelRouteInfo> {
        serde_json::from_value(serde_json::json!([
            {"model":"claude-opus-4-8","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""},
            {"model":"claude-opus-5-6","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""},
            {"model":"claude-sonnet-5","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""},
            {"model":"gpt-5.1-codex","provider":"OpenAI","api_method":"openai-api","available":false,"detail":"no API key"},
            {"model":"glm-5","provider":"OpenCode Go","api_method":"openai-oauth","available":true,"detail":""},
            {"model":"deepseek-v4","provider":"DeepSeek","api_method":"openai-api","available":true,"detail":""}
        ]))
        .unwrap()
    }

    #[test]
    fn sheet_rows_show_model_names_and_mark_the_current_route() {
        let sheet = build(&routes(), &[], "claude-opus-5-6", "Claude", None, &[], "", false);
        let titles: Vec<&str> = sheet.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Current", "Claude", "OpenCode Go", "DeepSeek"]);
        let current = &sheet.sections[0].rows[0];
        assert_eq!(current.title, "Opus 5.6", "the row names the model, not the provider");
        assert_eq!(current.detail, "subscription");
        assert!(current.selected);
        assert!(current.spec.as_deref().is_some_and(|s| s == "claude-oauth:claude-opus-5-6"));
        // Newest model first, and never a second copy of the current route.
        let claude: Vec<&str> = sheet.sections[1].rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(claude, ["Sonnet 5", "Opus 4.8"]);
        assert!(sheet.sections[1].rows.iter().all(|r| !r.selected));
        // OpenAI has no route the server can serve, so its header stays hidden.
        assert_eq!(sheet.hidden, 1);
        assert!(sheet.sections.iter().all(|s| s.title != "OpenAI"));
    }

    #[test]
    fn sheet_filter_and_unavailable_toggle_reveal_the_rest() {
        let filtered = build(&routes(), &[], "claude-opus-5-6", "Claude", None, &[], "deep", false);
        let titles: Vec<&str> = filtered.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["DeepSeek"]);
        assert_eq!(filtered.hidden, 0);

        let open = build(&routes(), &[], "claude-opus-5-6", "Claude", None, &[], "", true);
        let titles: Vec<&str> = open.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Current", "Claude", "OpenCode Go", "DeepSeek", "OpenAI"]);
        let openai = &open.sections[4].rows[0];
        assert_eq!(openai.title, "GPT-5.1 Codex");
        assert_eq!(openai.detail, "no API key");
        assert!(!openai.available && openai.spec.is_none());
        assert_eq!(open.hidden, 0);
    }

    #[test]
    fn sheet_recent_routes_follow_the_current_route() {
        let recent = ["openai-oauth:glm-5".to_string(), "openai-api:deepseek-v4".to_string()];
        let sheet = build(&routes(), &[], "claude-opus-5-6", "Claude", None, &recent, "", false);
        let titles: Vec<&str> = sheet.sections.iter().map(|s| s.title.as_str()).collect();
        // A provider whose only route is already listed gets no section of its own.
        assert_eq!(titles, ["Current", "Recent", "Claude"]);
        let rows: Vec<&str> = sheet.sections[1].rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(rows, ["GLM 5", "Deepseek v4"]);
        let mut seen: Vec<&str> = sheet
            .sections
            .iter()
            .flat_map(|s| s.rows.iter().map(|r| r.title.as_str()))
            .collect();
        let total = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), total, "no route shows twice");
    }

    #[test]
    fn the_current_route_prefers_the_login_type_and_a_usable_route() {
        let routes: Vec<ModelRouteInfo> = serde_json::from_value(serde_json::json!([
            {"model":"claude-haiku-5","provider":"Anthropic","api_method":"claude-api","available":false,"detail":"no API key"},
            {"model":"claude-haiku-5","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""},
            {"model":"claude-opus-5-6","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""}
        ]))
        .unwrap();
        let sheet = build(&routes, &[], "claude-haiku-5", "Claude", Some("oauth"), &[], "", false);
        let current = &sheet.sections[0].rows[0];
        assert_eq!(sheet.sections[0].title, "Current");
        assert_eq!(current.title, "Haiku 5");
        assert_eq!(current.detail, "subscription", "the subscription route is marked, not the API key one");
        assert!(current.selected && current.available);
        assert_eq!(current.spec.as_deref(), Some("claude-oauth:claude-haiku-5"));
        // The API key route for the same model cannot run, so it waits behind
        // the toggle instead of sitting in the section.
        let claude: Vec<&str> = sheet.sections[1].rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(claude, ["Opus 5.6"]);
        assert_eq!(sheet.hidden, 1);
    }

    #[test]
    fn an_unusable_recent_route_stays_out_of_the_sheet() {
        let recent = ["openai-api:gpt-5.1-codex".to_string()];
        let sheet = build(&routes(), &[], "claude-opus-5-6", "Claude", None, &recent, "", false);
        assert!(sheet.sections.iter().all(|s| s.title != "Recent"));
        assert_eq!(sheet.hidden, 1);
    }

    #[test]
    fn browser_only_web_routes_stay_out_even_from_recent() {
        let routes: Vec<ModelRouteInfo> = serde_json::from_value(serde_json::json!([
            {"model":"claude-opus-5-6","provider":"Anthropic","api_method":"claude-oauth","available":true,"detail":""},
            {"model":"gpt-5.6-pro[web]","provider":"ChatGPT Web","api_method":"chatgpt-web","available":true,"detail":""}
        ]))
        .unwrap();
        let recent = ["chatgpt-web:gpt-5.6-pro[web]".to_string()];
        let sheet = build(&routes, &[], "claude-opus-5-6", "Claude", None, &recent, "", false);
        let titles: Vec<&str> = sheet.sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Current", "Claude"], "no web section and no web Recent row");
        assert!(sheet
            .sections
            .iter()
            .flat_map(|s| s.rows.iter())
            .all(|r| !r.title.contains("GPT-5.6 Pro")));
        assert_eq!(sheet.hidden, 1, "the web route waits behind the toggle");
        // The toggle can list it, but it still cannot be picked.
        let open = build(&routes, &[], "claude-opus-5-6", "Claude", None, &recent, "", true);
        let row = open
            .sections
            .iter()
            .flat_map(|s| s.rows.iter())
            .find(|r| r.title == "GPT-5.6 Pro (web)")
            .expect("the web route reads under its model name");
        assert!(!row.available && row.spec.is_none());
    }

    #[test]
    fn bare_model_names_still_appear() {
        let models = vec!["claude-opus-5-6".to_string(), "gpt-5.1".to_string()];
        let sheet = build(&[], &models, "gpt-5.1", "", None, &[], "", false);
        assert_eq!(sheet.sections.len(), 1);
        let rows: Vec<&str> = sheet.sections[0].rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(rows, ["Opus 5.6", "GPT-5.1"]);
        assert!(sheet.sections[0].rows[1].selected);
    }
}
