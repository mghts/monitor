//! The shared, public part of a theme's configuration. Never store access
//! policies or provider credentials here.
use super::{valid_sites, App, Deserialize, Result, Value};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Display {
    pub home: Vec<String>,
    pub display: String,
    pub show_region: bool,
    pub media: bool,
    pub quality: bool,
    pub details: Option<Vec<String>>,
    pub history: bool,
    pub show_dns: bool,
    pub show_time: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            home: vec![],
            display: "prefer4".into(),
            show_region: false,
            media: true,
            quality: true,
            details: None,
            history: true,
            show_dns: true,
            show_time: true,
        }
    }
}

pub(crate) fn valid_display(value: &Value) -> bool {
    serde_json::from_value::<Display>(value.clone()).is_ok_and(|d| {
        matches!(d.display.as_str(), "prefer4" | "both" | "ipv4" | "ipv6")
            && valid_sites(&d.home)
            && d.details.as_ref().is_none_or(|v| valid_sites(v))
    })
}

impl Display {
    pub(super) fn read(app: &App) -> Result<Self> {
        let short = crate::frontend::active_short(app)?;
        let key = crate::api::theme_config_key(&short);
        let Some(saved) = app.db.lookup(&key)? else { return Ok(Self::default()) };
        let mut theme: Value = serde_json::from_str(&saved)?;
        Ok(theme
            .get_mut("networkChecks")
            .and_then(|v| serde_json::from_value(v.take()).ok())
            .unwrap_or_default())
    }
}
