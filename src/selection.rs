use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// Indices always refer to the complete enumeration printed by `list`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MonitorFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub all: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug)]
pub struct MonitorInfo {
    pub id: String,
    pub model_name: Option<String>,
}

pub fn select_indices(monitors: &[MonitorInfo], filter: &MonitorFilter) -> Result<Vec<usize>> {
    if filter.index.is_some() && filter.all {
        bail!("monitor.index and monitor.all cannot be used together");
    }
    let matches: Vec<_> = monitors
        .iter()
        .enumerate()
        .filter(|(index, monitor)| {
            filter.index.is_none_or(|want| want == *index)
                && filter.id.as_ref().is_none_or(|want| want == &monitor.id)
                && filter
                    .model_name
                    .as_ref()
                    .is_none_or(|want| monitor.model_name.as_ref() == Some(want))
        })
        .map(|(index, _)| index)
        .collect();
    match matches.len() {
        0 => bail!("no matching display found; run `kvm-switch list` and check your selector"),
        1 => Ok(matches),
        _ if filter.all => Ok(matches),
        n => bail!(
            "{n} displays match; run `kvm-switch list`, then use --display INDEX for one \
             or --all for all matching displays. IDs and model names may be duplicated."
        ),
    }
}

/// Store an ID only if unique; otherwise preserve the user's enumeration index.
pub fn saved_filter(monitors: &[MonitorInfo], index: usize) -> MonitorFilter {
    let id = &monitors[index].id;
    if !id.is_empty() && monitors.iter().filter(|monitor| monitor.id == *id).count() == 1 {
        MonitorFilter {
            id: Some(id.clone()),
            ..Default::default()
        }
    } else {
        MonitorFilter {
            index: Some(index),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unnamed_twins() -> Vec<MonitorInfo> {
        (0..2)
            .map(|_| MonitorInfo {
                id: "Gigabyte M32U".into(),
                model_name: None,
            })
            .collect()
    }

    #[test]
    fn unnamed_twins_require_explicit_selection() {
        let monitors = unnamed_twins();
        assert!(select_indices(&monitors, &MonitorFilter::default()).is_err());
        let filter = MonitorFilter {
            index: Some(1),
            ..Default::default()
        };
        assert_eq!(select_indices(&monitors, &filter).unwrap(), vec![1]);
    }

    #[test]
    fn duplicate_ids_are_not_treated_as_unique() {
        let filter = MonitorFilter {
            id: Some("Gigabyte M32U".into()),
            ..Default::default()
        };
        assert!(select_indices(&unnamed_twins(), &filter).is_err());
    }

    #[test]
    fn all_selects_every_unnamed_twin() {
        let filter = MonitorFilter {
            all: true,
            ..Default::default()
        };
        assert_eq!(
            select_indices(&unnamed_twins(), &filter).unwrap(),
            vec![0, 1]
        );
    }

    #[test]
    fn indices_are_global_not_relative_to_filtered_matches() {
        let monitors = vec![
            MonitorInfo {
                id: "other".into(),
                model_name: Some("Other".into()),
            },
            MonitorInfo {
                id: "one".into(),
                model_name: Some("M32U".into()),
            },
            MonitorInfo {
                id: "two".into(),
                model_name: Some("M32U".into()),
            },
        ];
        let filter = MonitorFilter {
            index: Some(2),
            model_name: Some("M32U".into()),
            ..Default::default()
        };
        assert_eq!(select_indices(&monitors, &filter).unwrap(), vec![2]);
        let filter = MonitorFilter {
            all: true,
            model_name: Some("M32U".into()),
            ..Default::default()
        };
        assert_eq!(select_indices(&monitors, &filter).unwrap(), vec![1, 2]);
    }

    #[test]
    fn missing_and_invalid_targets_fail() {
        assert!(
            select_indices(
                &[],
                &MonitorFilter {
                    all: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            select_indices(
                &unnamed_twins(),
                &MonitorFilter {
                    index: Some(2),
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(
            select_indices(
                &unnamed_twins(),
                &MonitorFilter {
                    index: Some(0),
                    all: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn setup_round_trips_unknown_models_without_placeholder_filters() {
        let filter = saved_filter(&unnamed_twins(), 1);
        assert_eq!(filter.index, Some(1));
        let encoded = toml::to_string(&filter).unwrap();
        let decoded: MonitorFilter = toml::from_str(&encoded).unwrap();
        assert_eq!(select_indices(&unnamed_twins(), &decoded).unwrap(), vec![1]);
        assert!(!encoded.contains("unknown"));
    }

    #[test]
    fn setup_preserves_unique_ids_and_escapes_toml() {
        let monitors = vec![MonitorInfo {
            id: "port\"\\one".into(),
            model_name: None,
        }];
        let encoded = toml::to_string(&saved_filter(&monitors, 0)).unwrap();
        let decoded: MonitorFilter = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.id.as_deref(), Some("port\"\\one"));
        assert_eq!(select_indices(&monitors, &decoded).unwrap(), vec![0]);
    }
}
