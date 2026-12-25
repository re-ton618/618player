//! Two apps, each a process of its own, that know nothing of each other but
//! what mDNS tells them, on a network made for them: two namespaces with a
//! cable between, which nothing else is on. The computer's drops what comes
//! in unasked, but for mDNS, as a desktop's firewall does; and what either
//! sends anywhere else than to the other is counted.
//!
//! The test runs itself again as each part of it: first as the network
//! ([`network`]), which then runs it as the two apps ([`app`]). Where the
//! system lets nobody make a namespace nothing is run.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin, Command as Process, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Instant;

use super::*;

/// Which part of the test this process is, and what an app is called and
/// where it is installed.
const PART: &str = "SYNC618_PART";
const NAMED: &str = "SYNC618_NAME";
const AT: &str = "SYNC618_AT";

#[test]
fn two_apps_find_each_other_through_a_firewall_and_sync() {
    run("finds", "two_apps_find_each_other_through_a_firewall_and_sync");
}

/// The line breaks for real, each in the middle of one file: the phone gets
/// another address, the computer's app is killed, and the cable is pulled.
#[test]
#[ignore = "takes most of a minute"]
fn a_file_outlives_another_address_a_killed_app_and_a_pulled_cable() {
    run("breaks", "a_file_outlives_another_address_a_killed_app_and_a_pulled_cable");
}

/// The two have a VPN between them that is quicker than the network they are
/// both on. The network is used all the same, and nothing is cut; and once it
/// is gone the file goes on over the VPN.
#[test]
fn a_vpn_beside_the_network_cuts_nothing_and_does_once_the_network_is_gone() {
    run("vpn", "a_vpn_beside_the_network_cuts_nothing_and_does_once_the_network_is_gone");
}

/// The phone is where the computer has a way to over the internet alone: a
/// line that goes there does not last.
#[test]
fn a_line_that_goes_off_the_network_is_closed() {
    run("strays", "a_line_that_goes_off_the_network_is_closed");
}

fn run(scene: &str, test: &'static str) {
    match std::env::var(PART).as_deref() {
        Ok("app") => app(),
        Ok(_) => network(scene, test),
        Err(_) => {
            let can = |program: &str, args: &[&str]| {
                let mut process = Process::new(program);
                process.args(args).stdout(Stdio::null()).stderr(Stdio::null());
                process.status().is_ok_and(|status| status.success())
            };
            // All that a scene is made of: a CI's machine may let namespaces
            // be made and have no such cable, wall or delay to put in them.
            let made = "ip link add sync618a type veth peer name sync618b; ip link add sync618d type dummy
                        nft add table inet wall; nsenter -t $$ -n true; awk 'BEGIN { exit 0 }'
                        tc qdisc add dev sync618a root tbf rate 200mbit burst 256k latency 50ms
                        tc qdisc add dev sync618b root handle 1: netem delay 30ms
                        tc qdisc add dev sync618b parent 1:1 tbf rate 40mbit burst 256k latency 50ms";
            if !can("unshare", &["-rn", "sh", "-ec", made]) {
                eprintln!("not run: this system lets nobody make a network of their own");
                return;
            }
            let output = again(Process::new("unshare").arg("-rn"), test).env(PART, scene).output();
            let output = output.unwrap();
            // Told only of a run that failed, or that is to be looked at.
            print!("{}", String::from_utf8_lossy(&output.stdout));
            eprint!("{}", String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success());
        }
    }
}

/// This test once more, by way of `process`.
fn again<'a>(process: &'a mut Process, test: &str) -> &'a mut Process {
    process
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", &format!("platform::sync::tests::network::{test}")])
        .args(["--nocapture", "--include-ignored"])
}

/// An app, told what to do line by line and telling what comes of it.
fn app() {
    let at = PathBuf::from(std::env::var(AT).unwrap());
    let setting = Setting {
        home: at.clone(),
        free: Arc::new(place::free),
        alone: false,
    };
    let link = Link::spawn_with(setting, |event| {
        match event {
            Event::Devices(devices) => {
                for Device { id, name, paired, near, ready, .. } in devices {
                    println!("\n@device {id} {name} {paired} {near} {}", ready.is_some());
                }
            }
            Event::Code { digits, .. } => println!("\n@code {digits}"),
            Event::Opened(at) => println!("\n@at {}", at[0]),
            Event::Paired(device) => println!("\n@paired {device}"),
            Event::File { step, .. } => match step {
                Step::Begun { size, .. } => println!("\n@begun {size}"),
                Step::Moved(bytes) => println!("\n@moved {bytes}"),
                Step::Done { already, .. } => println!("\n@done {already}"),
                Step::Waits => println!("\n@waits"),
                Step::Failed(why) => println!("\n@failed {why:?}"),
            },
            Event::Strayed(_) => println!("\n@strayed"),
            Event::Left(_) => println!("\n@left"),
            other => println!("\n@other {other:?}"),
        }
        true
    });
    link.send(Command::Open {
        name: std::env::var(NAMED).unwrap(),
        into: Some(at.join("Music")),
    });
    for line in std::io::stdin().lines() {
        let line = line.unwrap();
        let words: Vec<&str> = line.split(' ').collect();
        match words[..] {
            ["search"] => link.send(Command::Search(true)),
            ["rest"] => link.send(Command::Search(false)),
            ["dial", at] => link.send(Command::Dial(Address::read(at).unwrap())),
            ["show"] => link.send(Command::ShowCode),
            ["pair", device, code] => link.send(Command::Pair {
                device: DeviceId::read(device).unwrap(),
                code: code.to_owned(),
            }),
            ["take", device] => link.send(Command::Take {
                from: DeviceId::read(device).unwrap(),
                takes: true,
            }),
            ["send", device, name] => link.send(Command::Send {
                to: DeviceId::read(device).unwrap(),
                files: vec![Outgoing {
                    file: 1,
                    path: at.join("Music").join(name),
                    name: vec!["From the phone".to_owned(), name.to_owned()],
                }],
            }),
            _ => panic!("not told: {line}"),
        }
    }
    link.finish();
}

/// A process that does not outlive what is done with it, however that ends:
/// one that is left has the test wait for it.
struct Ends(Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// An app that runs, as the network has it.
struct App {
    process: Ends,
    tell: ChildStdin,
    told: Receiver<String>,
    name: &'static str,
}

impl App {
    /// Runs it, by way of `inside`: the namespace it is in.
    fn runs(name: &'static str, at: &Path, mut inside: Process, test: &str) -> Self {
        let mut process = again(&mut inside, test)
            .env(PART, "app")
            .env(NAMED, name)
            .env(AT, at)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (say, told) = channel();
        let stdout = BufReader::new(process.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if let Some(line) = line.strip_prefix('@') {
                    let _ = say.send(line.to_owned());
                }
            }
        });
        let tell = process.stdin.take().unwrap();
        Self {
            process: Ends(process),
            tell,
            told,
            name,
        }
    }

    fn tell(&mut self, line: &str) {
        writeln!(self.tell, "{line}").unwrap();
    }

    /// What `is` makes of the first line it makes something of.
    fn until<T>(&mut self, what: &str, mut is: impl FnMut(&[&str]) -> Option<T>) -> T {
        let begun = Instant::now();
        let mut before = Vec::new();
        // Long, as only what fails ever waits for all of it.
        while let Some(left) = Duration::from_secs(120).checked_sub(begun.elapsed()) {
            match self.told.recv_timeout(left) {
                Ok(line) => {
                    let words: Vec<&str> = line.split(' ').collect();
                    if let Some(is) = is(&words) {
                        eprintln!("{} after {:?}: {what}", self.name, begun.elapsed());
                        return is;
                    }
                    before.push(line);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => panic!("{} ended: {before:#?}", self.name),
            }
        }
        panic!("{}, {what}: not in time, but {before:#?}", self.name);
    }

    /// The device called `name`, once it is found.
    fn finds(&mut self, name: &str) -> String {
        self.until("finds the other", |line| match line {
            ["device", id, called, _, "true", _] if *called == name => Some((*id).to_owned()),
            _ => None,
        })
    }

    fn ready(&mut self) {
        self.until("ready", |line| matches!(line, ["device", .., "true"]).then_some(()));
    }

    /// Until more than `bytes` of the file are there: how many.
    fn moved(&mut self, bytes: u64) -> u64 {
        self.until("moves on", |line| match line {
            ["moved", now] => now.parse().ok().filter(|now| *now > bytes),
            ["done", _] => panic!("done before it was broken off"),
            _ => None,
        })
    }

    fn ends(mut self) {
        drop(self.tell);
        assert!(self.process.0.wait().unwrap().success());
    }

    /// It is cut off in the middle of whatever it does.
    fn killed(self) {}
}

/// Runs a program to its end: what it said.
fn sh(line: &str) -> String {
    let output = Process::new("sh").args(["-ec", line]).output().unwrap();
    assert!(output.status.success(), "{line}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

/// Both of the network's ends, and what happens on it.
fn network(scene: &str, test: &str) {
    // The phone is in a namespace that lives as long as this process.
    let phones = Process::new("unshare").args(["-n", "sleep", "600"]).spawn().unwrap();
    let phones = Ends(phones);
    let phone = phones.0.id();
    sh(&format!(
        "while [ \"$(readlink /proc/{phone}/ns/net)\" = \"$(readlink /proc/self/ns/net)\" ]; do sleep 0.02; done
         ip link set lo up
         ip link add sync618a type veth peer name sync618b netns {phone}
         ip addr add 10.61.8.1/24 dev sync618a
         ip link set sync618a up
         ip route add default via 10.61.8.254
         nft -f - <<END
         table inet wall {{
             chain in {{
                 type filter hook input priority 0; policy drop;
                 iif lo accept
                 ct state established,related accept
                 ip daddr 224.0.0.251 udp dport 5353 accept
                 counter
             }}
             chain out {{
                 type filter hook output priority 0; policy accept;
                 oif lo accept
                 meta l4proto {{ udp, tcp }} ip daddr != {{ 10.61.8.0/24, 224.0.0.251 }} counter comment \"away\"
                 meta l4proto {{ udp, tcp }} meta nfproto ipv6 counter comment \"away\"
             }}
         }}
END"
    ));
    let on_phone = |line: &str| sh(&format!("nsenter -t {phone} -n sh -ec '{line}'"));
    on_phone(
        "ip link set lo up
         ip addr add 10.61.8.2/24 dev sync618b
         ip link set sync618b up
         ip route add default via 10.61.8.254
         tc qdisc add dev sync618b root tbf rate 200mbit burst 256k latency 50ms",
    );

    let installs = tempfile::tempdir().unwrap();
    let at = |name: &str| installs.path().join(name);
    for name in ["Computer", "Phone"] {
        fs::create_dir_all(at(name).join("Music")).unwrap();
    }
    if scene == "strays" {
        // The computer is on a network of the phone's, and not the phone on
        // one of the computer's: that has a public address.
        on_phone("ip addr del 10.61.8.2/24 dev sync618b; ip addr add 203.0.113.2/24 dev sync618b
                  ip link add sync618d type dummy; ip addr add 10.61.9.1/16 dev sync618d noprefixroute
                  ip link set sync618d up; ip route add 10.61.8.1/32 dev sync618b");
        sh("ip route add 203.0.113.0/24 dev sync618a");
    }
    if scene == "vpn" {
        // A way of its own, as a tunnel is: an address each, and no network.
        sh(&format!(
            "ip link add sync618v type veth peer name sync618w netns {phone}
             ip addr add 100.64.0.1/32 dev sync618v; ip link set sync618v up
             ip route add 100.64.0.2/32 dev sync618v
             nft insert rule inet wall in iif sync618v accept
             nft insert rule inet wall out oif sync618v accept"
        ));
        on_phone("ip addr add 100.64.0.2/32 dev sync618w; ip link set sync618w up
                  ip route add 100.64.0.1/32 dev sync618w
                  tc qdisc add dev sync618w root tbf rate 200mbit burst 256k latency 50ms
                  tc qdisc del dev sync618b root
                  tc qdisc add dev sync618b root handle 1: netem delay 30ms
                  tc qdisc add dev sync618b parent 1:1 tbf rate 40mbit burst 256k latency 50ms");
        // What waits in a queue as the network goes is sent again only after
        // a while that is as long as the queue was: it is none too long.
    }
    if scene == "strays" {
        let id = |name: &str| -> DeviceId {
            let keys = crate::platform::keys::hold(&at(name).join("keys"), crate::platform::keys::Purpose::Sync);
            keys.unwrap().key().public().into()
        };
        for (one, other) in [("Computer", "Phone"), ("Phone", "Computer")] {
            Paired::load(&at(one).join("sync")).unwrap().keep(id(other), other).unwrap();
        }
    }
    let runs_computer = || App::runs("Computer", &at("Computer"), Process::new("env"), test);
    let mut computer = runs_computer();
    let mut inside = Process::new("nsenter");
    inside.args(["-t", &phone.to_string(), "-n"]);
    let mut mobile = App::runs("Phone", &at("Phone"), inside, test);

    if scene == "strays" {
        let phone_at = mobile.until("open", |line| match line {
            ["at", at] => Some((*at).to_owned()),
            _ => None,
        });
        computer.tell(&format!("dial {phone_at}"));
        computer.ready();
        let begun = Instant::now();
        computer.until("the line is closed", |line| (line == ["strayed"]).then_some(()));
        // Not for its silence, which takes longer to tell.
        assert!(begun.elapsed() < Duration::from_secs(3));
        computer.killed();
        mobile.killed();
        return;
    }

    // Neither tells of itself before it is asked to look.
    mobile.tell("search");
    let begun = Instant::now();
    while let Ok(line) = mobile.told.recv_timeout(Duration::from_millis(1500)) {
        assert!(!line.starts_with("device"), "{line}");
        assert!(begun.elapsed() < PATIENCE);
    }
    computer.tell("search");
    let id = mobile.finds("Computer");
    let phone = computer.finds("Phone");
    computer.tell("show");
    let code = computer.until("a code", |line| match line {
        ["code", code] => Some((*code).to_owned()),
        _ => None,
    });
    mobile.tell(&format!("pair {id} {code}"));
    mobile.until("paired", |line| (line == ["paired", &id]).then_some(()));
    computer.until("paired", |line| (line[0] == "paired").then_some(()));
    mobile.ready();

    let megabytes = match scene {
        "finds" => 4,
        // Some seconds on the network, and as much again for the VPN.
        "vpn" => 32,
        _ => 100,
    };
    let song = bytes(megabytes * 1024 * 1024);
    fs::write(at("Phone").join("Music/One.flac"), &song).unwrap();
    // Neither user looks for the other any more: what follows it finds out
    // by itself.
    mobile.tell("rest");
    computer.tell("rest");
    computer.tell(&format!("take {phone}"));
    // Another word, answered once that one is taken: no file comes before it.
    computer.tell("show");
    computer.until("takes", |line| (line[0] == "code").then_some(()));
    mobile.tell(&format!("send {id} One.flac"));
    if scene == "breaks" {
        let mut came = computer.moved(10_000_000);
        on_phone("ip addr add 10.61.8.77/24 dev sync618b; ip addr del 10.61.8.2/24 dev sync618b
                  ip route replace default via 10.61.8.254");
        mobile.until("waits", |line| (line == ["waits"]).then_some(()));
        let goes_on = |app: &mut App, came: u64| {
            app.until("goes on", |line| match line {
                ["moved", from] => {
                    let from = from.parse::<u64>().unwrap();
                    assert!(from >= came, "from {from}, after {came}");
                    Some(from)
                }
                _ => None,
            })
        };
        came = goes_on(&mut computer, came);
        came = computer.moved(came + 10_000_000);

        computer.killed();
        computer = runs_computer();
        // It is not looked for by its user, but by the phone; and it is
        // opened as its user opens it.
        computer.tell(&format!("take {phone}"));
        computer.tell("search");
        came = goes_on(&mut computer, came);
        came = computer.moved(came + 10_000_000);

        sh("ip link set sync618a down");
        std::thread::sleep(Duration::from_secs(15));
        sh("ip link set sync618a up; ip route replace default via 10.61.8.254");
        goes_on(&mut computer, came);
    }
    if scene == "vpn" {
        // Until well after iroh found the other way.
        let carried = |name: &str| -> u64 {
            let told = sh(&format!("ip -s link show dev {name} | awk '/RX:/ {{ getline; print $1 }}'"));
            told.trim().parse().unwrap()
        };
        let begun = Instant::now();
        computer.until("half of it is there, in one go", |line| match line {
            ["moved", now] => now.parse().ok().filter(|now: &u64| *now > 17_000_000).map(|_| ()),
            ["strayed" | "waits" | "left"] | ["device", .., "false"] => panic!("cut: {line:?}"),
            _ => None,
        });
        let over_vpn = carried("sync618v");
        assert!(over_vpn < 1_000_000, "{over_vpn} bytes went over the VPN");
        assert!(begun.elapsed() > Duration::from_secs(3), "too soon to tell");
        sh("ip link set sync618a down");
        computer.until("it goes on over the VPN", |line| (line == ["done", "false"]).then_some(()));
        assert!(carried("sync618v") > 10_000_000);
        mobile.until("the song is there", |line| (line[0] == "done").then_some(()));
        assert!(fs::read(at("Computer").join("Music/From the phone/One.flac")).unwrap() == song);
        // An app that is closed says so at once.
        mobile.ends();
        computer.until("the phone left", |line| (line == ["left"]).then_some(()));
        computer.ends();
        return;
    }
    let done = |line: &[&str]| (line == ["done", "false"]).then_some(());
    mobile.until("the song is there", done);
    computer.until("the song is there", done);
    assert!(fs::read(at("Computer").join("Music/From the phone/One.flac")).unwrap() == song);

    mobile.ends();
    computer.ends();
    // Nothing went anywhere but to the other of the two.
    let rules = sh("nft list ruleset");
    let away: BTreeMap<usize, &str> =
        rules.lines().enumerate().filter(|(_, line)| line.contains("\"away\"")).collect();
    assert_eq!(away.len(), 2, "{rules}");
    assert!(away.values().all(|line| line.contains("packets 0 ")), "{rules}");
}
