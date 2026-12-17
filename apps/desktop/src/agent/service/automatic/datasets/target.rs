//! Resolve relative quantities against the original search exactly once.
//! Only absolute targets are persisted, so a retry cannot add another batch.
use super::{
    quota::{Quantity, Quota, Scope},
    DatasetSearch, Topic,
};

#[derive(Debug)]
pub(super) enum Target {
    Discover,
    Total(usize),
    Each(usize),
    // One absolute target per original direction. Counts may be unequal.
    Groups(Vec<usize>),
}

impl Target {
    pub fn resolve(
        request: Quota<'_>,
        prior_scope: Scope,
        saved: Option<&DatasetSearch>,
        count: usize,
    ) -> Option<Self> {
        let per_topic = match request.scope {
            Scope::PerTopic => true,
            Scope::Total => false,
            Scope::Inherit if matches!(request.quantity, Quantity::Additional(_)) => false,
            Scope::Inherit => match prior_scope {
                Scope::PerTopic => true,
                Scope::Total => false,
                Scope::Inherit => saved.is_some_and(|task| task.per_topic),
            },
        };
        match request.quantity {
            Quantity::AtLeast(n) => Some(if per_topic {
                Self::Each(n)
            } else {
                Self::Total(n)
            }),
            Quantity::Additional(n) if !per_topic => Some(Self::Total(count.saturating_add(n))),
            Quantity::Additional(n) => Some(match saved {
                None => Self::Each(n),
                Some(task) => Self::increments(task, n),
            }),
            Quantity::Continue => {
                let task = saved?;
                if task.per_topic {
                    let targets = task
                        .groups
                        .iter()
                        .map(|g| task.minimum.or(g.minimum))
                        .collect::<Option<Vec<_>>>()?;
                    if task
                        .groups
                        .iter()
                        .zip(&targets)
                        .any(|(g, n)| g.ids.len() < *n)
                    {
                        return Some(task.minimum.map_or(Self::Groups(targets), Self::Each));
                    }
                } else if let Some(n) = task.minimum.filter(|&n| count < n) {
                    return Some(Self::Total(n));
                } else if task.minimum.is_none() && task.groups.iter().any(|g| g.ids.is_empty()) {
                    return Some(Self::Each(1));
                }
                Some(Self::increments(task, 1))
            }
        }
    }

    fn increments(saved: &DatasetSearch, n: usize) -> Self {
        Self::Groups(
            saved
                .groups
                .iter()
                .map(|g| g.ids.len().saturating_add(n))
                .collect(),
        )
    }

    pub fn satisfied(&self, index: usize, topic: &Topic, total: usize) -> bool {
        match self {
            Self::Total(n) => total >= *n,
            _ => topic.ids.len() >= self.topic_minimum(index).unwrap_or(1),
        }
    }

    pub fn limit(&self, index: usize, topic: &Topic, total: usize, capacity: usize) -> usize {
        match self {
            Self::Total(n) => capacity.min(*n),
            Self::Groups(targets) => {
                capacity.min(total.saturating_add(targets[index].saturating_sub(topic.ids.len())))
            }
            _ => capacity,
        }
    }

    pub fn topic_minimum(&self, index: usize) -> Option<usize> {
        match self {
            Self::Each(n) => Some(*n),
            Self::Groups(targets) => Some(targets[index]),
            _ => None,
        }
    }

    pub fn summary(
        &self,
        met: usize,
        groups: usize,
        matched: usize,
        count: usize,
        added: usize,
    ) -> String {
        match self {
            Self::Discover => format!("{groups} 个方向中有 {matched} 个找到候选数据集，共 {count} 条。"),
            Self::Total(target) => {
                let status = if count >= *target {
                    "已达标".to_owned()
                } else {
                    format!("还差 {} 个", target - count)
                };
                format!("按合计至少 {target} 个数据集核对，本次新增 {added} 条，去重后共 {count} 条，{status}。")
            }
            Self::Each(target) => format!("按每个方向至少 {target} 个数据集核对，{met}/{groups} 个方向已达标。本次新增 {added} 条，去重后共 {count} 条。"),
            Self::Groups(_) => format!("按各方向的新增目标核对，{met}/{groups} 个方向已达标。本次新增 {added} 条，去重后共 {count} 条。"),
        }
    }
}
