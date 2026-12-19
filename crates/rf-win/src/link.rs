//! `dsexplorer:` links, per user (HKCU, no admin rights): the payment page's "Open DS Explorer" button, after paying, brings
//! DS Explorer up, which by then has activated itself (the owner, 2026-12-19). The link carries nothing the app acts on: it opens a
//! window as a start with no folder does, so a link from any page can do no more than open DS Explorer.

use windows_registry::CURRENT_USER;

const KEY: &str = r"Software\Classes\dsexplorer";

/// Written at the install and at every update (so an install that moved is followed), removed by the uninstall.
pub fn register(exe: &str) -> anyhow::Result<()> {
    let k = CURRENT_USER.create(KEY)?;
    k.set_string("", "URL:DS Explorer")?;
    k.set_string("URL Protocol", "")?;
    k.create("DefaultIcon")?.set_string("", format!("\"{exe}\",0"))?;
    k.create(r"shell\open\command")?.set_string("", format!("\"{exe}\" \"%1\""))?;
    Ok(())
}

pub fn unregister() {
    let _ = CURRENT_USER.remove_tree(KEY);
}

/// A start from such a link (`dsexplorer:` or `dsexplorer://…`): not a folder to open. (No Windows path starts so: a drive is one
/// letter.)
pub fn is_link(arg: &str) -> bool {
    arg.get(..11).is_some_and(|p| p.eq_ignore_ascii_case("dsexplorer:"))
}

#[cfg(test)]
mod tests {
    use super::is_link;

    #[test]
    fn only_dsexplorer_links_are_links() {
        assert!(is_link("dsexplorer://licensed"));
        assert!(is_link("DSExplorer:"));
        assert!(!is_link(r"C:\dsexplorer:"));
        assert!(!is_link(r"D:\software's"));
        assert!(!is_link("dsexplorer"));
        assert!(!is_link("shell:MyComputerFolder"));
    }
}
