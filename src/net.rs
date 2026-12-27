//! Where phones find this PC, and whether Windows lets them in.

use crate::{elog, info};
use std::net::Ipv4Addr;
use windows::core::{w, Result, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, HWND};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// The rule's name in Windows' firewall.
const RULE: &str = "TIDE Phone Drop";

#[derive(Clone, Debug, PartialEq)]
struct Way {
    at: Ipv4Addr,
    wifi: bool,
    /// It leads on to somewhere: a router.
    on: bool,
    /// This PC's own hotspot.
    hotspot: bool,
    /// Another program's network inside this PC, or a tunnel out of it.
    made: bool,
    metric: u32,
}

/// This PC's address on the network a phone is likely on too.
pub fn here() -> Option<Ipv4Addr> {
    best(ways().map_err(|e| elog!("phone drop: no networks ({:#x})", e.code().0)).ok()?)
}

fn best(mut ways: Vec<Way>) -> Option<Ipv4Addr> {
    ways.retain(|w| !w.made && !w.at.is_loopback() && !w.at.is_link_local() && !w.at.is_unspecified());
    // A phone is on the Wi-Fi; by cable the PC mostly is on the same network.
    ways.sort_by_key(|w| (!w.on && !w.hotspot, w.hotspot, !w.wifi, w.metric));
    ways.first().map(|w| w.at)
}

fn ways() -> Result<Vec<Way>> {
    unsafe {
        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size = 16 * 1024u32;
        let mut room: Vec<u64> = Vec::new();
        for _ in 0..4 {
            room.resize(size as usize / 8 + 1, 0);
            let code = GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(room.as_mut_ptr() as _), &mut size);
            if code == ERROR_BUFFER_OVERFLOW.0 {
                continue;
            }
            if code != 0 {
                return Err(windows::Win32::Foundation::WIN32_ERROR(code).into());
            }
            let mut out = Vec::new();
            let mut a = room.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
            while let Some(n) = a.as_ref() {
                a = n.Next;
                if n.OperStatus != IfOperStatusUp {
                    continue;
                }
                let said = n.Description.to_string().unwrap_or_default().to_lowercase();
                let hotspot = said.contains("wi-fi direct virtual");
                let virtual_ones = ["virtual", "hyper-v", "vmware", "virtualbox", "tap-", "wintun", "wireguard", "vpn", "tunnel", "tailscale", "zerotier", "loopback", "docker", "wsl", "bluetooth"];
                let made = !hotspot && (!matches!(n.IfType, 6 | 71) || virtual_ones.iter().any(|v| said.contains(v)));
                let mut u = n.FirstUnicastAddress;
                while let Some(x) = u.as_ref() {
                    u = x.Next;
                    let Some(sa) = (x.Address.lpSockaddr as *const SOCKADDR_IN).as_ref().filter(|s| s.sin_family == AF_INET) else { continue };
                    out.push(Way { at: Ipv4Addr::from(u32::from_be(sa.sin_addr.S_un.S_addr)), wifi: n.IfType == 71, on: !n.FirstGatewayAddress.is_null(), hotspot, made, metric: n.Ipv4Metric });
                }
            }
            return Ok(out);
        }
        Err(ERROR_BUFFER_OVERFLOW.into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Door {
    Open,
    /// Windows' firewall doesn't know TIDE yet.
    Shut,
    /// Windows is set to refuse everyone on this network.
    Barred,
}

/// Would Windows' firewall let a phone in?
pub fn door() -> Door {
    look_at_door().unwrap_or_else(|e| {
        elog!("phone drop: the firewall doesn't say ({:#x})", e.code().0);
        Door::Shut
    })
}

fn look_at_door() -> Result<Door> {
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let now = policy.CurrentProfileTypes()?;
        let mine = [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC].into_iter().filter(|p| now & p.0 != 0);
        let (mut on, mut barred) = (false, false);
        for p in mine {
            on |= policy.get_FirewallEnabled(p)?.as_bool();
            barred |= policy.get_BlockAllInboundTraffic(p)?.as_bool();
        }
        if !on {
            return Ok(Door::Open);
        }
        if barred {
            return Ok(Door::Barred);
        }
        let exe = std::env::current_exe().unwrap_or_default().to_string_lossy().to_lowercase();
        let Ok(rule) = policy.Rules()?.Item(&BSTR::from(RULE)) else { return Ok(Door::Shut) };
        let same = rule.ApplicationName()?.to_string().to_lowercase() == exe;
        let good = same && rule.Enabled()?.as_bool() && rule.Action()? == NET_FW_ACTION_ALLOW && rule.Profiles()? & now == now;
        Ok(if good { Door::Open } else { Door::Shut })
    }
}

/// What Windows is asked to add: this program only, from the same network
/// only.
fn rule(exe: &str) -> String {
    format!("advfirewall firewall add rule name=\"{RULE}\" description=\"Lets phones on the same network reach TIDE while Phone Drop is open.\" dir=in action=allow program=\"{exe}\" protocol=TCP remoteip=localsubnet profile=any enable=yes")
}

/// Windows asks the user, once. True if they said yes.
pub fn ask_to_open(owner: HWND) -> bool {
    use windows::Win32::System::Threading::{WaitForSingleObject, GetExitCodeProcess};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    if crate::only_staged("ask Windows to let phones in") {
        return true;
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut folder = [0u16; 260];
    unsafe {
        let n = windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut folder)) as usize;
        let netsh = HSTRING::from(format!("{}\\netsh.exe", String::from_utf16_lossy(&folder[..n])));
        let say = HSTRING::from(rule(&exe.to_string_lossy()));
        let mut i = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            hwnd: owner,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(netsh.as_ptr()),
            lpParameters: PCWSTR(say.as_ptr()),
            ..Default::default()
        };
        if !ShellExecuteExW(&mut i).as_bool() || i.hProcess.is_invalid() {
            info!("phone drop: not let in");
            return false;
        }
        WaitForSingleObject(i.hProcess, 15_000);
        let mut code = 1;
        GetExitCodeProcess(i.hProcess, &mut code);
        windows::Win32::Foundation::CloseHandle(i.hProcess);
        info!("phone drop: Windows' firewall said {code}");
        code == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way(at: [u8; 4], wifi: bool, on: bool) -> Way {
        Way { at: at.into(), wifi, on, hotspot: false, made: false, metric: 25 }
    }

    #[test]
    fn the_likely_network() {
        let wifi = way([192, 168, 1, 7], true, true);
        let cable = way([192, 168, 0, 4], false, true);
        let vm = Way { made: true, ..way([172, 17, 0, 1], false, true) };
        let lost = way([169, 254, 3, 4], true, false);
        let spot = Way { hotspot: true, ..way([192, 168, 137, 1], true, false) };
        assert_eq!(best(vec![vm.clone(), cable.clone(), wifi.clone(), spot.clone()]), Some(wifi.at));
        assert_eq!(best(vec![vm.clone(), lost.clone(), cable.clone()]), Some(cable.at));
        assert_eq!(best(vec![vm.clone(), spot.clone()]), Some(spot.at));
        assert_eq!(best(vec![vm, lost]), None);
    }

    /// What this PC says, without its address.
    #[test]
    #[ignore]
    fn this_pc() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let t = std::time::Instant::now();
        let found = here().is_some();
        let net = t.elapsed();
        println!("a network: {found} in {net:?}; the firewall: {:?} in {:?}", door(), t.elapsed() - net);
    }
}
