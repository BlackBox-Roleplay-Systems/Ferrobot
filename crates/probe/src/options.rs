//! The probe's command line. The password is read from a file, never from the command line, so
//! that it stays out of the shell's history and the process list.

use std::path::PathBuf;

pub const USAGE: &str = "\
ferro-probe: teleports and crossings against real regions, timed and judged

  ferro-probe --user \"First Last\" --password-file FILE [options]

  OpenSim grids only: an address of Second Life (or one that may be) is refused before any
  traffic, whatever the scenario. Nothing turns that off.

  --login-uri URI       the grid's login address (http://127.0.0.1:9000/)
  --user NAME           the test account: \"First Last\" or a username
  --password-file FILE  a file holding its password
  --scenarios LIST      comma-separated: all (local, near, far, cross), local, near, far, cross,
                        bounce, lost-crossing, unreachable, restart, sit-cross, land,
                        land-guard, land-faults, abandoned-login, vanish, hypergrid,
                        hg-content, kick, bake, bom, groups, group-admin, objects, inventory,
                        social, scripts, ais, ais-hg, hg-social (all)
  --rounds N            rounds, each a fresh login (1)
  --bots N              bots at once, each running the scenarios (1): the first is --user, the
                        others the same name with 2, 3… after the last name, the same password
  --stagger MS          milliseconds between the bots' logins (250); 0 logs them in at once
  --same-spot           every bot teleports to the same spots (with --bots, each bot otherwise
                        has its own, 5 m apart, so bots don't land on each other)
  --allow-dangerous     confirm owner authorization for land-guard and land-faults (one bot only)
  --remote-admin-password-file FILE
                        the grid's RemoteAdmin password (OpenSim, at the login address): creates
                        the other bots' accounts and the partner's (group-admin, social),
                        restarts regions (restart, objects), kicks (kick)
  --remote-admin-uri URI
                        where RemoteAdmin answers (the login address): on a grid the login
                        address is the grid's, so name a region server's here
  --home REGION         where the bot starts and comes back to (Alpha)
  --near REGION         the home region's neighbour to the east (Beta)
  --far REGION          a region far from home (Gamma)
  --unreachable REGION  a region whose address the bot cannot reach (Delta)
  --land-at X,Y         the land scenarios' 32 m square in the home region, its south-west
                        corner on the 4 m grid (16,16); land also uses the east edge beside it
  --login-wait SECS     abandoned-login: how long the region may keep a login whose viewer never
                        connects before the next login must work (150)
  --hg-region GATE:REGION
                        hypergrid, hg-content, ais-hg, hg-social: a region of another grid, by its
                        gatekeeper and name (host:port:Region); the bot goes there and comes back
                        home through it
  --hg-near REGION      hypergrid: that region's neighbour to the east, crossed into and back
  --hg-partner NAME     hg-social: an account of the other grid (\"First Last\"); it logs in to
                        the --hg-region region
  --hg-partner-password-file FILE
                        the Hypergrid partner's own password file (required with --hg-partner)
  --hg-login-uri URI    hg-social: the other grid's login address
  --partner-home REGION group-admin: the region the second avatar logs in to (default --home);
                        another region server's, to see a change reach a region it was not made on
  --no-neighbours       keep no circuits to neighbour regions (a viewer keeps them)
  --json FILE           also write the lines to this file
";

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub login_uri: String,
    pub user: String,
    pub password_file: PathBuf,
    pub scenarios: Vec<Scenario>,
    pub rounds: u32,
    pub home: String,
    pub near: String,
    pub far: String,
    pub unreachable: String,
    pub neighbours: bool,
    pub json: Option<PathBuf>,
    pub bots: u32,
    pub stagger: u64,
    /// Every bot teleports to the same spots; otherwise each has its own (spread.rs).
    pub same_spot: bool,
    /// Explicit confirmation of owner authorization for deliberately destructive scenarios.
    pub allow_dangerous: bool,
    pub admin_password_file: Option<PathBuf>,
    /// RemoteAdmin's address, when it is not the login address (a grid's region server).
    pub admin_uri: Option<String>,
    pub land_at: (f32, f32),
    pub login_wait: u64,
    /// The hypergrid scenario's region of another grid, `host:port:Region`.
    pub hg_region: Option<String>,
    /// Its neighbour to the east, on that grid.
    pub hg_near: Option<String>,
    /// hg-social's partner: an account of the other grid.
    pub hg_partner: Option<String>,
    /// The Hypergrid partner's own password file; never the primary bot's password.
    pub hg_partner_password_file: Option<PathBuf>,
    /// The other grid's login address, for the partner.
    pub hg_login_uri: Option<String>,
    /// The group-admin scenario's second avatar logs in here; `home` when unset.
    pub partner_home: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    /// Teleports within the home region.
    Local,
    /// To the neighbour and back.
    Near,
    /// To a far region and back.
    Far,
    /// Flying over the border to the neighbour and back.
    Cross,
    /// Local teleports while standing, walking, flying and falling: does the avatar snap back?
    Bounce,
    /// A crossing whose CrossedRegion the bot drops, then what still works.
    LostCrossing,
    /// A teleport to a region the bot cannot reach, then what still works.
    Unreachable,
    /// The neighbour region restarts, then the home region with the bot in it (RemoteAdmin).
    Restart,
    /// Sitting on a box moved over the border and back, as on a vehicle.
    SitCross,
    /// Parcels divided and joined, the ground raised, lowered and reverted (the bot's land).
    Land,
    /// Another resident's land: dividing, joining, terraforming it and its ban list must fail.
    LandGuard,
    /// What a viewer never sends: a divide of no land, a terraform kept to no parcel. May leave
    /// the region damaged.
    LandFaults,
    /// A login whose viewer never connects, then a login of the same account: the region must
    /// have let go of the first by `--login-wait`.
    AbandonedLogin,
    /// The bot goes quiet without logging out, then logs in again once the region has timed it
    /// out.
    Vanish,
    /// To a region of another grid (Hypergrid), around it, and back home.
    Hypergrid,
    /// Content made on another grid (a taken box, a notecard) used back home.
    HgContent,
    /// The region console's `kick user`, plain and with `--force` (RemoteAdmin): the bot is told
    /// why, the regions let the agent go, and the next login works.
    Kick,
    /// Server-side baking: the region's bakes of the bot's outfit, fetched from the home
    /// region, the neighbour and after a new login.
    Bake,
    /// Bakes on Mesh: a test outfit of the probe's own textures (a Universal layer, a skirt)
    /// worn, kept through teleports, taken off.
    Bom,
    /// Groups as one resident uses them: make one, its roles and title, chat, a notice, leave and
    /// join again.
    Groups,
    /// Running a group with a second avatar: a closed group refuses a join, an invitation is
    /// accepted, a plain member can neither eject nor promote, a role given and taken back, an
    /// ejection.
    GroupAdmin,
    /// The bot's objects: a box made, moved, taken, rezzed again, deleted, worn and taken off,
    /// and one kept through a restart of the home region (RemoteAdmin).
    Objects,
    /// The bot's inventory: the system folders, folders and items made, moved, renamed, thrown
    /// away and brought back, a notecard and a texture, all still there after a new login.
    Inventory,
    /// Two avatars: local chat, IMs (one sent while the partner is offline), a friendship, a
    /// teleport offer, a notecard given.
    Social,
    /// A script saved, put into a box, run, touched, a dialog answered, stopped, started,
    /// reset, saved again in the box, and a compile error reported.
    Scripts,
    /// AIS v3 as the viewer drives it, through Tranquillity's operator checklist (checks 1 to
    /// 20): an empty-cache fetch, renames, deletes, Empty Trash, a library copy, an outfit, a
    /// wearable saved, thumbnails, favorites, sale and permissions, folder types, orphans, links,
    /// the limits and `tid` retries, then a relog and a region restart (RemoteAdmin, one bot; with
    /// several bots a second relog). Skipped when the region gives no InventoryAPIv3.
    Ais,
    /// AIS for a Hypergrid visitor: a tree made at home, then fetched, renamed, given a thumbnail
    /// and a favorite, an item removed, folders deleted and purged through the other grid's
    /// region's AIS (`--hg-region`), and read back at home.
    AisHg,
    /// IMs and a friendship across two grids: the bot visits the other grid's region, where a
    /// local of that grid (`--hg-partner`) chats, IMs and befriends it; then IMs between the
    /// grids once the bot is home, the friendship in both logins' buddy lists, and its end.
    HgSocial,
}

impl Scenario {
    fn parse(s: &str) -> Result<Vec<Scenario>, String> {
        Ok(match s {
            "all" => vec![
                Scenario::Local,
                Scenario::Near,
                Scenario::Far,
                Scenario::Cross,
            ],
            "local" => vec![Scenario::Local],
            "near" => vec![Scenario::Near],
            "far" => vec![Scenario::Far],
            "cross" => vec![Scenario::Cross],
            "bounce" => vec![Scenario::Bounce],
            "lost-crossing" => vec![Scenario::LostCrossing],
            "unreachable" => vec![Scenario::Unreachable],
            "restart" => vec![Scenario::Restart],
            "sit-cross" => vec![Scenario::SitCross],
            "land" => vec![Scenario::Land],
            "land-guard" => vec![Scenario::LandGuard],
            "land-faults" => vec![Scenario::LandFaults],
            "abandoned-login" => vec![Scenario::AbandonedLogin],
            "vanish" => vec![Scenario::Vanish],
            "hypergrid" => vec![Scenario::Hypergrid],
            "hg-content" => vec![Scenario::HgContent],
            "kick" => vec![Scenario::Kick],
            "bake" => vec![Scenario::Bake],
            "bom" => vec![Scenario::Bom],
            "groups" => vec![Scenario::Groups],
            "group-admin" => vec![Scenario::GroupAdmin],
            "objects" => vec![Scenario::Objects],
            "inventory" => vec![Scenario::Inventory],
            "social" => vec![Scenario::Social],
            "scripts" => vec![Scenario::Scripts],
            "ais" => vec![Scenario::Ais],
            "ais-hg" => vec![Scenario::AisHg],
            "hg-social" => vec![Scenario::HgSocial],
            _ => return Err(format!("unknown scenario: {s}")),
        })
    }
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            login_uri: "http://127.0.0.1:9000/".into(),
            user: String::new(),
            password_file: PathBuf::new(),
            scenarios: Scenario::parse("all")?,
            rounds: 1,
            home: "Alpha".into(),
            near: "Beta".into(),
            far: "Gamma".into(),
            unreachable: "Delta".into(),
            neighbours: true,
            json: None,
            bots: 1,
            stagger: 250,
            same_spot: false,
            allow_dangerous: false,
            admin_password_file: None,
            admin_uri: None,
            land_at: (16.0, 16.0),
            login_wait: 150,
            hg_region: None,
            hg_near: None,
            hg_partner: None,
            hg_partner_password_file: None,
            hg_login_uri: None,
            partner_home: None,
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--login-uri" => o.login_uri = value()?,
                "--user" => o.user = value()?,
                "--password-file" => o.password_file = value()?.into(),
                "--scenarios" => {
                    let list = value()?;
                    o.scenarios = Vec::new();
                    for s in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        for sc in Scenario::parse(s)? {
                            if !o.scenarios.contains(&sc) {
                                o.scenarios.push(sc);
                            }
                        }
                    }
                }
                "--rounds" => {
                    o.rounds = value()?
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("--rounds: a number, at least 1")?
                }
                "--home" => o.home = value()?,
                "--near" => o.near = value()?,
                "--far" => o.far = value()?,
                "--unreachable" => o.unreachable = value()?,
                "--bots" => {
                    o.bots = value()?
                        .parse()
                        .ok()
                        .filter(|n| (1..=100).contains(n))
                        .ok_or("--bots: a number from 1 to 100")?
                }
                "--stagger" => {
                    o.stagger = value()?
                        .parse()
                        .map_err(|_| "--stagger: a number of milliseconds")?
                }
                "--remote-admin-password-file" => o.admin_password_file = Some(value()?.into()),
                "--remote-admin-uri" => o.admin_uri = Some(value()?),
                "--land-at" => {
                    let v = value()?;
                    o.land_at = parse_land_at(&v)
                        .ok_or("--land-at: X,Y on the 4 m grid, X up to 192, Y up to 224")?;
                }
                "--login-wait" => {
                    o.login_wait = value()?
                        .parse()
                        .ok()
                        .filter(|n| (1..=3600).contains(n))
                        .ok_or("--login-wait: seconds, from 1 to 3600")?
                }
                "--hg-region" => {
                    let v = value()?;
                    if hg_region_name(&v).is_none() {
                        return Err("--hg-region: host:port:Region".into());
                    }
                    o.hg_region = Some(v);
                }
                "--hg-near" => o.hg_near = Some(value()?),
                "--hg-partner" => {
                    let v = value()?;
                    if v.split_whitespace().count() != 2 {
                        return Err("--hg-partner: an account as \"First Last\"".into());
                    }
                    o.hg_partner = Some(v.trim().to_owned());
                }
                "--hg-partner-password-file" => o.hg_partner_password_file = Some(value()?.into()),
                "--hg-login-uri" => o.hg_login_uri = Some(value()?),
                "--partner-home" => o.partner_home = Some(value()?),
                "--no-neighbours" => o.neighbours = false,
                "--same-spot" => o.same_spot = true,
                "--allow-dangerous" => o.allow_dangerous = true,
                "--json" => o.json = Some(value()?.into()),
                "-h" | "--help" => return Err(String::new()),
                _ => return Err(format!("unknown option: {arg}")),
            }
        }
        if o.user.is_empty() {
            return Err("--user is required".into());
        }
        if o.password_file.as_os_str().is_empty() {
            return Err("--password-file is required".into());
        }
        if o.scenarios.is_empty() {
            return Err("--scenarios: none given".into());
        }
        if o.hg_partner.is_some() && o.hg_partner_password_file.is_none() {
            return Err("--hg-partner needs --hg-partner-password-file".into());
        }
        if o.scenarios.contains(&Scenario::Restart) && o.admin_password_file.is_none() {
            return Err("--scenarios restart needs --remote-admin-password-file".into());
        }
        if o.scenarios.contains(&Scenario::Kick) && o.admin_password_file.is_none() {
            return Err("--scenarios kick needs --remote-admin-password-file".into());
        }
        if o.bots > 1 && o.scenarios.contains(&Scenario::Restart) {
            return Err("--scenarios restart runs with one bot".into());
        }
        // objects restarts the home region; social makes the partner's account
        for (sc, name) in [(Scenario::Objects, "objects"), (Scenario::Social, "social")] {
            if o.scenarios.contains(&sc) && o.admin_password_file.is_none() {
                return Err(format!(
                    "--scenarios {name} needs --remote-admin-password-file"
                ));
            }
        }
        if o.bots > 1 && o.scenarios.contains(&Scenario::Objects) {
            return Err("--scenarios objects runs with one bot".into());
        }
        if (o.scenarios.contains(&Scenario::Hypergrid)
            || o.scenarios.contains(&Scenario::HgContent)
            || o.scenarios.contains(&Scenario::AisHg))
            && o.hg_region.is_none()
        {
            return Err("--scenarios hypergrid, hg-content and ais-hg need --hg-region".into());
        }
        if o.scenarios.contains(&Scenario::HgSocial) {
            if o.hg_region.is_none() || o.hg_partner.is_none() || o.hg_login_uri.is_none() {
                return Err(
                    "--scenarios hg-social needs --hg-region, --hg-partner and --hg-login-uri"
                        .into(),
                );
            }
            // one partner account: several bots would befriend and unfriend it at once
            if o.bots > 1 {
                return Err("--scenarios hg-social runs with one bot".into());
            }
        }
        Ok(o)
    }

    /// The home grid's gatekeeper, `host:port`, from the login address: how another grid's map
    /// finds the way back.
    pub fn home_gate(&self) -> String {
        let uri = self.login_uri.trim();
        let rest = uri.split_once("://").map_or(uri, |(_, r)| r);
        rest.split('/').next().unwrap_or(rest).to_owned()
    }
}

/// The region's own name in a `host:port:Region` address: what the region calls itself once the
/// bot is there. `None` when the address has no gatekeeper or no name.
impl Options {
    /// The grid guard (ferro_client::grid): the probe runs only against OpenSim grids. Every
    /// address it would reach (the login, RemoteAdmin, another grid's gatekeeper) is checked
    /// before any traffic; an address that is, or may be, Second Life's refuses the run. No
    /// option turns this off.
    pub fn second_life_refusal(&self) -> Option<String> {
        let gate = self.hg_region.as_deref().map(|a| {
            let gate = a.trim().rsplit_once(':').map_or(a, |(g, _)| g);
            if gate.contains("://") {
                gate.to_owned()
            } else {
                format!("http://{gate}/")
            }
        });
        ferro_client::grid::refusal(
            std::iter::once(self.login_uri.as_str())
                .chain(self.admin_uri.as_deref())
                .chain(gate.as_deref())
                .chain(self.hg_login_uri.as_deref()),
        )
    }

    /// Deliberately destructive scenarios need an explicit authorization confirmation and must
    /// not share land rectangles between bots.
    pub fn dangerous_refusal(&self) -> Option<String> {
        let destructive = self
            .scenarios
            .iter()
            .any(|scenario| matches!(scenario, Scenario::LandGuard | Scenario::LandFaults));
        if !destructive {
            return None;
        }
        if !self.allow_dangerous {
            return Some(
                "refused: land-guard and land-faults need --allow-dangerous to confirm owner authorization"
                    .into(),
            );
        }
        if self.bots != 1 {
            return Some("refused: land-guard and land-faults require exactly one bot".into());
        }
        None
    }
}

pub fn hg_region_name(address: &str) -> Option<&str> {
    let (gate, name) = address.trim().rsplit_once(':')?;
    (!gate.is_empty() && !name.trim().is_empty()).then(|| name.trim())
}

/// The land square's corner: on the 4 m grid, the square inside the region and clear of the
/// 16 m at its east edge.
fn parse_land_at(v: &str) -> Option<(f32, f32)> {
    let (x, y) = v.split_once(',')?;
    let (x, y): (u32, u32) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
    (x % 4 == 0 && y % 4 == 0 && x <= 192 && y <= 224).then_some((x as f32, y as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Second Life, or what may be it, is refused before anything else, whatever the scenario.
    #[test]
    fn second_life_is_refused() {
        let base = [
            "--user",
            "Test Bot",
            "--password-file",
            "/dev/null",
            "--remote-admin-password-file",
            "/dev/null",
        ];
        let with = |extra: &[&str]| {
            let mut v = base.to_vec();
            v.extend_from_slice(extra);
            parse(&v).expect("options")
        };
        assert_eq!(with(&[]).second_life_refusal(), None);
        for uri in [
            "https://login.agni.lindenlab.com/cgi-bin/login.cgi",
            "https://login.aditi.lindenlab.com/cgi-bin/login.cgi",
            "https://secondlife.com.example/",
        ] {
            for scenarios in ["all", "kick", "restart", "groups"] {
                let o = with(&["--login-uri", uri, "--scenarios", scenarios]);
                let why = o.second_life_refusal().expect("refused");
                assert!(why.starts_with("refused:"), "{why}");
            }
            let o = with(&["--remote-admin-uri", uri]);
            assert!(o.second_life_refusal().is_some(), "{uri}");
        }
        let o = with(&["--hg-region", "sim.agni.secondlife.io:12035:Some Region"]);
        assert!(o.second_life_refusal().is_some());
        let o = with(&["--hg-region", "127.0.0.1:9400:Alder"]);
        assert_eq!(o.second_life_refusal(), None);
        let o = with(&[
            "--hg-login-uri",
            "https://login.agni.lindenlab.com/cgi-bin/login.cgi",
        ]);
        assert!(o.second_life_refusal().is_some(), "the other grid's login");
        let o = with(&["--hg-login-uri", "http://172.17.0.1:9700/"]);
        assert_eq!(o.second_life_refusal(), None);
    }

    #[test]
    fn hg_social_needs_the_other_grid_and_its_partner() {
        let base = [
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "hg-social",
        ];
        let region = ["--hg-region", "172.17.0.1:9700:Cedar"];
        let partner = [
            "--hg-partner",
            "Bravo Friend",
            "--hg-partner-password-file",
            "partner-pw",
        ];
        let login = ["--hg-login-uri", "http://172.17.0.1:9700/"];
        let with = |more: &[&[&str]]| parse(&[&base[..], &more.concat()].concat());
        assert!(with(&[]).is_err(), "nothing of the other grid");
        assert!(with(&[&partner, &login]).is_err(), "no --hg-region");
        assert!(with(&[&region, &login]).is_err(), "no --hg-partner");
        assert!(with(&[&region, &partner]).is_err(), "no --hg-login-uri");
        let no_password = ["--hg-partner", "Bravo Friend"];
        assert!(
            with(&[&region, &no_password, &login]).is_err(),
            "no partner password file"
        );
        let o = with(&[&region, &partner, &login]).expect("options");
        assert_eq!(o.scenarios, vec![Scenario::HgSocial]);
        assert_eq!(o.hg_partner.as_deref(), Some("Bravo Friend"));
        assert_eq!(o.hg_login_uri.as_deref(), Some("http://172.17.0.1:9700/"));
        assert_eq!(
            hg_region_name(o.hg_region.as_deref().unwrap()),
            Some("Cedar")
        );
        // no RemoteAdmin needed: the partner's account is the other grid's own
        assert_eq!(o.admin_password_file, None);
        assert!(
            with(&[&region, &["--hg-partner", "Bravo"], &login]).is_err(),
            "the partner as First Last"
        );
        assert!(
            with(&[&region, &partner, &login, &["--bots", "2"]]).is_err(),
            "one partner, one bot"
        );
        // the options alone do no harm to the other scenarios
        let o = parse(&[
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "local",
            "--hg-partner",
            "Bravo Friend",
            "--hg-partner-password-file",
            "partner-pw",
        ])
        .expect("options");
        assert_eq!(o.hg_login_uri, None);
    }

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn hg_content_needs_a_region_of_another_grid() {
        let base = [
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "hg-content",
        ];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        assert!(with(&[]).is_err(), "no --hg-region");
        let o = with(&["--hg-region", "172.17.0.1:9400:Cedar"]).expect("options");
        assert_eq!(o.scenarios, vec![Scenario::HgContent]);
    }

    #[test]
    fn ais_hg_needs_a_region_of_another_grid() {
        let base = [
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "ais-hg",
        ];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        assert!(with(&[]).is_err(), "no --hg-region");
        let o = with(&["--hg-region", "172.17.0.1:9400:Cedar"]).expect("options");
        assert_eq!(o.scenarios, vec![Scenario::AisHg]);
    }

    #[test]
    fn hypergrid_needs_a_region_of_another_grid() {
        let base = [
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "hypergrid",
        ];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        assert!(with(&[]).is_err(), "no --hg-region");
        assert!(with(&["--hg-region", "Cedar"]).is_err(), "no gatekeeper");
        assert!(
            with(&["--hg-region", "172.17.0.1:9400:"]).is_err(),
            "no name"
        );
        let o = with(&[
            "--hg-region",
            "172.17.0.1:9400:Cedar",
            "--hg-near",
            "Dogwood",
            "--login-uri",
            "http://172.17.0.1:9300/",
        ])
        .expect("options");
        assert_eq!(o.scenarios, vec![Scenario::Hypergrid]);
        assert_eq!(
            hg_region_name(o.hg_region.as_deref().unwrap()),
            Some("Cedar")
        );
        assert_eq!(o.hg_near.as_deref(), Some("Dogwood"));
        assert_eq!(o.home_gate(), "172.17.0.1:9300");
        assert_eq!(
            hg_region_name("grid.example.invalid:8002:Some Region"),
            Some("Some Region")
        );
    }

    #[test]
    fn defaults_are_the_rigs() {
        let o = parse(&["--user", "Test User", "--password-file", "pw"]).expect("options");
        assert_eq!(o.user, "Test User");
        assert_eq!(
            o.scenarios,
            vec![
                Scenario::Local,
                Scenario::Near,
                Scenario::Far,
                Scenario::Cross
            ]
        );
        assert_eq!((o.rounds, o.neighbours), (1, true));
        assert_eq!(
            (o.home.as_str(), o.near.as_str(), o.far.as_str()),
            ("Alpha", "Beta", "Gamma")
        );
    }

    #[test]
    fn scenarios_listed_once_each_in_order() {
        let o = parse(&[
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "bounce, local,all",
            "--rounds",
            "3",
            "--no-neighbours",
        ])
        .expect("options");
        assert_eq!(
            o.scenarios,
            vec![
                Scenario::Bounce,
                Scenario::Local,
                Scenario::Near,
                Scenario::Far,
                Scenario::Cross
            ]
        );
        assert_eq!((o.rounds, o.neighbours), (3, false));
        assert!(!o.same_spot);
        let o = parse(&["--user", "u", "--password-file", "pw", "--same-spot"]).expect("options");
        assert!(o.same_spot);
    }

    #[test]
    fn destructive_scenarios_need_authorization_and_one_bot() {
        let base = || {
            parse(&[
                "--user",
                "u",
                "--password-file",
                "pw",
                "--scenarios",
                "land-guard",
            ])
            .expect("options")
        };
        assert!(base().dangerous_refusal().is_some());
        let mut authorized = base();
        authorized.allow_dangerous = true;
        assert!(authorized.dangerous_refusal().is_none());
        authorized.bots = 2;
        assert!(authorized.dangerous_refusal().is_some());
        let ordinary = parse(&["--user", "u", "--password-file", "pw"]).expect("options");
        assert!(ordinary.dangerous_refusal().is_none());
    }

    #[test]
    fn remote_admin_elsewhere() {
        let o = parse(&[
            "--user",
            "u",
            "--password-file",
            "pw",
            "--remote-admin-password-file",
            "ra",
            "--remote-admin-uri",
            "http://127.0.0.1:9810/",
        ])
        .expect("options");
        assert_eq!(o.admin_uri.as_deref(), Some("http://127.0.0.1:9810/"));
    }

    #[test]
    fn bots_and_restarts() {
        let o = parse(&[
            "--user",
            "u",
            "--password-file",
            "pw",
            "--bots",
            "4",
            "--remote-admin-password-file",
            "ra",
        ])
        .expect("options");
        assert_eq!(o.bots, 4);
        assert_eq!(o.admin_password_file, Some(PathBuf::from("ra")));
        assert_eq!(o.admin_uri, None);
        let base = ["--user", "u", "--password-file", "pw"];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        assert!(with(&["--bots", "0"]).is_err());
        assert!(with(&["--bots", "101"]).is_err());
        assert!(with(&["--scenarios", "restart"]).is_err(), "no RemoteAdmin");
        assert!(
            with(&[
                "--scenarios",
                "restart",
                "--remote-admin-password-file",
                "ra",
                "--bots",
                "2"
            ])
            .is_err(),
            "restarts with one bot"
        );
        assert!(
            with(&[
                "--scenarios",
                "restart",
                "--remote-admin-password-file",
                "ra"
            ])
            .is_ok()
        );
    }

    #[test]
    fn the_content_scenarios() {
        let base = ["--user", "u", "--password-file", "pw"];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        let ra = ["--remote-admin-password-file", "ra"];
        let o = with(
            &[
                &["--scenarios", "objects,inventory,social,scripts"][..],
                &ra,
            ]
            .concat(),
        )
        .expect("options");
        assert_eq!(
            o.scenarios,
            vec![
                Scenario::Objects,
                Scenario::Inventory,
                Scenario::Social,
                Scenario::Scripts
            ]
        );
        assert!(with(&["--scenarios", "scripts"]).is_ok());
        assert!(
            with(&["--scenarios", "inventory"]).is_ok(),
            "no RemoteAdmin needed"
        );
        assert!(
            with(&["--scenarios", "objects"]).is_err(),
            "the restart needs RemoteAdmin"
        );
        assert!(
            with(&["--scenarios", "social"]).is_err(),
            "the partner's account needs RemoteAdmin"
        );
        assert!(
            with(&[&["--scenarios", "objects", "--bots", "2"][..], &ra].concat()).is_err(),
            "restarts with one bot"
        );
        assert!(with(&[&["--scenarios", "social", "--bots", "2"][..], &ra].concat()).is_ok());
    }

    #[test]
    fn the_session_scenarios_and_the_login_wait() {
        let base = ["--user", "u", "--password-file", "pw"];
        let with = |more: &[&str]| parse(&[&base[..], more].concat());
        let o = with(&["--scenarios", "abandoned-login,vanish"]).expect("options");
        assert_eq!(
            o.scenarios,
            vec![Scenario::AbandonedLogin, Scenario::Vanish]
        );
        assert_eq!(o.login_wait, 150);
        assert_eq!(
            with(&["--login-wait", "30"]).expect("options").login_wait,
            30
        );
        assert!(with(&["--login-wait", "0"]).is_err());
        assert!(with(&["--login-wait", "soon"]).is_err());
    }

    #[test]
    fn wrong_options_are_refused() {
        assert!(parse(&["--password-file", "pw"]).is_err());
        assert!(parse(&["--user", "u"]).is_err());
        assert!(parse(&["--user", "u", "--password-file", "pw", "--rounds", "0"]).is_err());
        assert!(parse(&["--user", "u", "--password-file", "pw", "--scenarios", "fly"]).is_err());
        assert!(parse(&["--user", "u", "--password-file", "pw", "--wat"]).is_err());
        assert!(parse(&["--user"]).is_err());
    }

    #[test]
    fn the_land_square_is_on_the_grid_and_in_the_region() {
        let o = parse(&[
            "--user",
            "u",
            "--password-file",
            "pw",
            "--scenarios",
            "land,land-guard",
        ])
        .expect("options");
        assert_eq!(o.scenarios, vec![Scenario::Land, Scenario::LandGuard]);
        assert_eq!(o.land_at, (16.0, 16.0));
        assert_eq!(parse_land_at("64, 200"), Some((64.0, 200.0)));
        for bad in ["63,64", "196,0", "0,228", "0", "a,b", "-4,0"] {
            assert_eq!(parse_land_at(bad), None, "{bad}");
        }
    }
}
