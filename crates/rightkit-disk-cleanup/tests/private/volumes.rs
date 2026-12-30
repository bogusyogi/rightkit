use super::*;

#[test]
fn a_network_share_is_named_from_its_mount_line_without_the_user() {
    let table = "/dev/disk3s1 on /Volumes/Data (apfs, local, journaled)\n\
        //ann@nas/Media on /Volumes/Media (smbfs, nodev, nosuid)\n\
        nas:/export on /Volumes/Old Files (nfs)\n";
    let share = |mount| share_in_mount_table(table, mount);
    assert_eq!(share("/Volumes/Media").as_deref(), Some("nas/Media"));
    assert_eq!(share("/Volumes/Old Files").as_deref(), Some("nas:/export"));
    assert_eq!(share("/Volumes/Data"), None);
    assert_eq!(share("/Volumes/Med"), None);
}
