//! How much memory the server may count on, for the defaults of its limits.

/// The machine's memory in bytes, or the container's limit if that is lower.
/// None where the system does not tell.
pub fn memory() -> Option<usize> {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    smaller(read("/proc/meminfo").as_deref(),
        read("/sys/fs/cgroup/memory.max").or_else(|| read("/sys/fs/cgroup/memory/memory.limit_in_bytes")).as_deref())
}

/// From the text of `/proc/meminfo` and of the control group's limit, which
/// is `max` or a huge number when there is none.
pub fn smaller(meminfo: Option<&str>, group: Option<&str>) -> Option<usize> {
    let machine = meminfo.and_then(|text| text.lines().find_map(|l| l.strip_prefix("MemTotal:")))
        .and_then(|l| l.split_whitespace().next())
        .and_then(|kb| kb.parse::<usize>().ok())
        .map(|kb| kb.saturating_mul(1024));
    let limit = group.and_then(|text| text.trim().parse::<usize>().ok()).filter(|n| *n > 0);
    match (machine, limit) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, None) => a,
        // Without the machine's size a limit can't be told from "none".
        (None, Some(_)) => None,
    }
}

/// The default budget for the images of all databases, and that for private
/// write sets: an eighth of the memory each, at least 256 MB.
pub fn image_budget(memory: Option<usize>) -> usize {
    memory.map_or(0, |n| n / 8).max(256 * 1024 * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        let info = Some("MemTotal:       2048 kB\nMemFree: 1 kB\n");
        assert!(smaller(info, None) == Some(2097152));
        assert!(smaller(info, Some("max\n")) == Some(2097152));
        assert!(smaller(info, Some("1048576\n")) == Some(1048576));
        assert!(smaller(info, Some("9223372036854771712\n")) == Some(2097152));
        assert!(smaller(info, Some("0")) == Some(2097152));
        assert!(smaller(None, Some("1048576")) == None);
        assert!(smaller(Some("nonsense"), None) == None);
        assert!(image_budget(None) == 268435456);
        assert!(image_budget(Some(1 << 30)) == 268435456);
        assert!(image_budget(Some(32 << 30)) == 4 << 30);
    }
}
