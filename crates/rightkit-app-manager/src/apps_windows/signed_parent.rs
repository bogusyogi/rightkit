//! Proving that a helper was started by its own signed sibling program.

use super::installer::powershell_within;
use std::path::Path;
use std::time::Duration;

/// How long the signature check may run.
const SIGNATURE_WITHIN: Duration = Duration::from_secs(6);

/// `Some` only when this process's parent is the program `sibling` in this program's own folder,
/// both files carry a valid Authenticode signature from the same certificate whose simple name is
/// `signer`, and the parent's process id still names the same program after the check.
pub fn signed_sibling_parent(sibling: &str, signer: &str) -> Option<()> {
    let pid = rightkit_child_process::process_table()
        .ok()?
        .into_iter()
        .find(|p| p.pid == std::process::id())?
        .parent_pid;
    let parent = rightkit_win_ui::process::image_path(pid)?;
    let current = std::env::current_exe().ok()?;
    let expected = current.parent()?.join(sibling);
    if !Path::new(&parent)
        .as_os_str()
        .eq_ignore_ascii_case(expected.as_os_str())
    {
        return None;
    }
    let check = powershell_within(
        r#"
Import-Module "$PSHOME\Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1" -ErrorAction Stop
$a = Get-AuthenticodeSignature -LiteralPath $env:RIGHTKIT_CHILD
$b = Get-AuthenticodeSignature -LiteralPath $env:RIGHTKIT_PARENT
if ($a.Status -eq 'Valid' -and $b.Status -eq 'Valid' -and $a.SignerCertificate -and $b.SignerCertificate -and
    $a.SignerCertificate.Equals($b.SignerCertificate) -and
    $a.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false) -eq $env:RIGHTKIT_SIGNER) {
    [Console]::Out.Write('verified')
}
"#,
        &[
            ("RIGHTKIT_CHILD", current.to_str()?),
            ("RIGHTKIT_PARENT", parent.as_str()),
            ("RIGHTKIT_SIGNER", signer),
        ],
        SIGNATURE_WITHIN,
    )?;
    (check.code == 0
        && check.out == "verified"
        && rightkit_win_ui::process::image_path(pid)? == parent)
        .then_some(())
}
