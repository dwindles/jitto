//! Commands that always need a yes, even with "run commands without asking" switched on.
//! This is a second look for the person, not a sandbox: a command that is allowed can do anything the user can.
use regex::Regex;
use std::sync::OnceLock;

const RULES: &[(&str, &str)] = &[
    (r"\b(del|erase|rd|rmdir|rm|ri|remove-item|shred|unlink|rimraf)\b", "deletes files"),
    (r"\brobocopy\b.*\s/(mir|purge|move|mov)\b", "deletes files"),
    (r"\b(shutil\.rmtree|os\.(remove|unlink|rmdir)|fs\.(rm|unlink|rmdir)|(rm|unlink|rmdir)sync)\b", "deletes files"),
    (r"\b(format|diskpart|bcdedit|vssadmin|cipher|fsutil|mountvol|takeown|icacls)\b(\.exe)?\s", "changes disks or permissions"),
    (r"\bgit\b.*\b(reset\s+--hard|clean|push|rebase|filter-branch|checkout\s+(--|\.)|restore|branch\s+-d|stash\s+(drop|clear))", "can lose or publish git work"),
    (r"\b(reg|regedit|sc|schtasks|setx|netsh|wmic|net\s+(user|localgroup|stop))\b(\.exe)?\s", "changes Windows settings"),
    (r"\b(shutdown|taskkill|stop-process|stop-service|logoff|kill)\b", "stops programs or the PC"),
    (r"\b(curl|wget|iwr|irm|invoke-webrequest|invoke-restmethod|bitsadmin|certutil|start-bitstransfer|ssh|scp|sftp|ftp)\b", "uses the internet"),
    (r"\b(npm|pnpm|yarn|bun|pip3?|cargo|winget|choco|scoop|gem|go|dotnet\s+tool)\s+(i|install|add|publish|global)\b|\bnpx\b|\bpip3?\s+install\b", "installs or publishes packages"),
    (r"\b(powershell|pwsh)\b(\.exe)?.*\s-e(nc|ncodedcommand|c)?\b|\b(iex|invoke-expression)\b|frombase64string", "runs hidden or downloaded code"),
    (r"\b(runas|start-process\b.*-verb)\b", "asks for admin rights"),
    (r"%(appdata|localappdata|userprofile|systemroot|windir|programfiles|homepath)[^%]*%|\$env:|\$home\b|~[\\/]", "reaches outside the project"),
    (r"(^|[\s\x22'=(])\.\.([\\/]|\s|$)", "reaches outside the project"),
];

pub fn why(command: &str, root: &str) -> Option<&'static str> {
    static R: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let rules = R.get_or_init(|| RULES.iter().map(|(p, w)| (Regex::new(&format!("(?i){p}")).expect("rule"), *w)).collect());
    // cmd.exe drops carets, so "d^el" is "del".
    let plain = command.replace('^', "");
    if let Some((_, w)) = rules.iter().find(|(r, _)| r.is_match(&plain)) {
        return Some(w);
    }
    static ABS: OnceLock<Regex> = OnceLock::new();
    let abs = ABS.get_or_init(|| Regex::new(r#"(?i)(?:^|[^a-z0-9])([a-z]:[\\/][^"'\s]*|\\\\[^"'\s]+)"#).expect("rule"));
    // Compare with the root taken out first, so a root with spaces in it still counts as inside.
    let low = plain.to_lowercase().replace('/', "\\");
    let inside = low.replace(&format!("{}\\", root.to_lowercase()), "").replace(&format!("{}\"", root.to_lowercase()), "");
    abs.is_match(&inside).then_some("reaches outside the project")
}
