//! Starting a program at sign-in through a scheduled task.
//!
//! The Run key is slow: Windows starts its programs one at a time, about 30 s
//! apart, so a program near the end waits minutes. A logon task starts at once,
//! and for the current user alone it needs no admin rights.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks(args: &[&str]) -> io::Result<bool> {
    let status = Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn task_xml(program: &str, arguments: &str, user: &str) -> String {
    let (program, arguments, user) = (xml_escape(program), xml_escape(arguments), xml_escape(user));
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>\
<Principals><Principal id=\"A\"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType>\
<RunLevel>LeastPrivilege</RunLevel></Principal></Principals>\
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\
<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\
<ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Enabled>true</Enabled></Settings>\
<Actions Context=\"A\"><Exec><Command>{program}</Command><Arguments>{arguments}</Arguments></Exec></Actions></Task>"
    )
}

/// Makes (or replaces) the task `name` that runs `program arguments` at sign-in.
pub fn create(name: &str, program: &Path, arguments: &str) -> io::Result<()> {
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap_or_default(),
        std::env::var("USERNAME").unwrap_or_default()
    );
    let xml = task_xml(&program.display().to_string(), arguments, &user);
    let file = std::env::temp_dir().join(format!("tern-task-{}-{name}.xml", std::process::id()));
    // schtasks wants UTF-16 with a byte order mark.
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&file, bytes)?;
    let made = schtasks(&[
        "/Create",
        "/TN",
        name,
        "/XML",
        &file.display().to_string(),
        "/F",
    ]);
    let _ = std::fs::remove_file(&file);
    if made? {
        Ok(())
    } else {
        Err(io::Error::other("could not create the sign-in task"))
    }
}

/// Removes the task `name`; none there is fine.
pub fn delete(name: &str) {
    let _ = schtasks(&["/Delete", "/TN", name, "/F"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_escapes_what_xml_cannot_hold() {
        let xml = task_xml("C:\\a & b\\x.exe", "--dock", "PC\\me");
        assert!(xml.contains("C:\\a &amp; b\\x.exe"));
        assert!(xml.contains("<Arguments>--dock</Arguments>"));
    }

    #[test]
    fn makes_and_removes_a_task() {
        let name = format!("TernLogonTest{}", std::process::id());
        create(&name, Path::new("C:\\Windows\\System32\\notepad.exe"), "").unwrap();
        assert!(schtasks(&["/Query", "/TN", &name]).unwrap());
        delete(&name);
        assert!(!schtasks(&["/Query", "/TN", &name]).unwrap());
    }
}
