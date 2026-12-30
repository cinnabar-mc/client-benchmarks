//! Builds, checks and restores the saved worlds.
use crate::{
    adapters::{read_json, write_json},
    interrupt,
    unastar::{Inputs, Server, config, write_files},
};
use anyhow::{Context, Result, ensure};
use bench_scenes::{FREEZE, World, world_id};
use bench_schema::{SUITE, Scene};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

/// Describes a snapshot. It holds no paths or machine names, so it can move to another rig.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub world: String,
    /// The commands, checks and packs that this CLI would use now.
    pub recipe_sha256: String,
    pub server_revision: String,
    pub server_sha256: String,
    pub game_data_sha256: String,
    pub java_jar_sha256: String,
    pub columns: u32,
    pub files: BTreeMap<String, String>,
}

const MANIFEST: &str = "world.json";
/// The folder of the only world, below the snapshot and below `worlds` of the server.
const WORLD: &str = "default";
/// Marks a world folder that this tool may replace.
const RESTORED: &str = "restored-by-client-benchmarks";

fn sha256(mut source: impl io::Read) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut source, &mut hash)?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Hash every file below `root` by its relative path.
fn hash_tree(root: &Path) -> Result<BTreeMap<String, String>> {
    fn visit(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            interrupt::check()?;
            let path = entry?.path();
            if path.is_dir() {
                visit(root, &path, files)?;
            } else {
                let name = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                files.insert(name, sha256(File::open(&path)?)?);
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files)?;
    Ok(files)
}

/// The server binary, the game data and the JAR.
fn hashes(inputs: &Inputs) -> Result<[String; 3]> {
    Ok([
        sha256(File::open(&inputs.server)?)?,
        digest(&hash_tree(&inputs.game_data)?)?,
        sha256(File::open(&inputs.java_jar)?)?,
    ])
}

fn digest(value: &impl Serialize) -> Result<String> {
    sha256(&*serde_json::to_vec(value)?)
}

/// Chunks with containers stay in memory until the next autosave, so save often while building.
fn build_config() -> String {
    config(12, 1, None, false)
}

fn recipe(world: &World) -> Result<String> {
    // `Debug` prints every field, so any change to a recipe changes the digest.
    sha256(format!("{FREEZE:?}{world:?}{}", build_config()).as_bytes())
}

/// Copy a world without LevelDB's log and lock.
fn copy_world(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        interrupt::check()?;
        let entry = entry?;
        let name = entry.file_name();
        if ["LOG", "LOG.old", "LOCK"].iter().any(|skip| name == *skip) {
            continue;
        }
        if entry.file_type()?.is_dir() {
            copy_world(&entry.path(), &to.join(name))?;
        } else {
            fs::copy(entry.path(), to.join(name))?;
        }
    }
    Ok(())
}

impl Snapshot {
    /// Read a snapshot and require it to match the recipe of this CLI.
    pub fn open(worlds: &Path, id: &str, scene: Scene) -> Result<Self> {
        let path = worlds.join(id).join(MANIFEST);
        ensure!(
            path.is_file(),
            "no world {id}. Run `client-benchmarks prepare --scenes {}` first",
            scene.name()
        );
        let snapshot: Self = read_json(&path)?;
        ensure!(
            snapshot.recipe_sha256 == recipe(&World::of(scene))?
                && snapshot.server_revision == SUITE.server_revision,
            "world {id} was built from another recipe or server revision. Prepare it in a fresh folder"
        );
        Ok(snapshot)
    }

    /// One value to compare between rigs that share a copied snapshot.
    pub fn digest(&self) -> Result<String> {
        digest(&self.files)
    }

    /// Name the inputs that differ from those that built this world.
    pub fn changed(&self, inputs: &Inputs) -> Result<Vec<&'static str>> {
        let built = [
            ("server binary", &self.server_sha256),
            ("game data", &self.game_data_sha256),
            ("Java server JAR", &self.java_jar_sha256),
        ];
        let now = hashes(inputs)?;
        let changed = built.into_iter().zip(now).filter(|((_, a), b)| *a != b);
        Ok(changed.map(|((name, _), _)| name).collect())
    }

    /// Replace the server's world by an identical copy. Never remove a world from elsewhere.
    pub fn restore(&self, worlds: &Path, server: &Path) -> Result<()> {
        let target = server.join("worlds");
        let mark = target.join(RESTORED);
        if target.try_exists()? {
            ensure!(
                mark.is_file(),
                "server/worlds holds a world that this tool did not restore. Move it away first"
            );
            fs::remove_dir_all(&target)?;
        }
        fs::create_dir_all(&target)?;
        File::create_new(mark)?;
        let world = target.join(WORLD);
        copy_world(&worlds.join(&self.world).join(WORLD), &world)?;
        ensure!(
            hash_tree(&world)? == self.files,
            "world {} changed since it was prepared",
            self.world
        );
        Ok(())
    }
}

/// Build the worlds that `scenes` need below `out`. Keep those that are already there.
pub fn prepare(scenes: &[Scene], out: &Path, inputs: &Inputs) -> Result<()> {
    fs::create_dir_all(out)?;
    let mut wanted: Vec<Scene> = vec![];
    for &scene in scenes {
        if !wanted
            .iter()
            .any(|other| world_id(*other) == world_id(scene))
        {
            wanted.push(scene);
        }
    }
    let hashes = hashes(inputs)?;
    println!(
        "Unastar has to be revision {}. Its file cannot prove that.",
        SUITE.server_revision
    );
    for scene in wanted {
        let id = world_id(scene);
        if out.join(id).try_exists()? {
            let snapshot = Snapshot::open(out, id, scene)?;
            println!("{id} · ready · {}", snapshot.digest()?);
            continue;
        }
        let snapshot = build(scene, out, inputs, &hashes)
            .with_context(|| format!("world {id} could not be built. Read {id}.log"))?;
        println!(
            "{id} · {} columns · {}",
            snapshot.columns,
            snapshot.digest()?
        );
    }
    Ok(())
}

/// A server folder with a world in it.
fn server_dir(parent: &Path) -> Result<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir_in(parent)?;
    fs::write(dir.path().join("unastar.toml"), build_config())?;
    let world = dir.path().join("worlds").join(WORLD);
    fs::create_dir_all(&world)?;
    Ok((dir, world))
}

fn build(scene: Scene, out: &Path, inputs: &Inputs, hashes: &[String; 3]) -> Result<Snapshot> {
    let recipe_sha256 = recipe(&World::of(scene))?;
    let world = World::of(scene);
    let columns = world.terrain.chunks();
    // Outside the temporary folders, so that it outlives a failed build.
    let log = out.join(format!("{}.log", world.id));
    if log.try_exists()? {
        fs::remove_file(&log)?;
    }
    let (dir, folder) = server_dir(out)?;
    write_files(&folder, &world.pack)?;
    let mut server = Server::start(inputs, dir.path(), &log)?;
    server.run(&FREEZE)?;
    server.run(&["scoreboard objectives add bench dummy"])?;
    for step in &world.build {
        server.step(step)?;
    }
    let terminal = io::stdout().is_terminal();
    server.generate(world.terrain, |done| {
        if terminal {
            print!("\r{} · {done} of {columns} columns", world.id);
            let _ = io::stdout().flush();
        }
    })?;
    if terminal {
        println!();
    }
    server.stop()?;

    // Reopen a copy, because only the saved world counts.
    let staged = tempfile::tempdir_in(out)?;
    copy_world(&folder, &staged.path().join(WORLD))?;
    let (check, folder) = server_dir(out)?;
    copy_world(&staged.path().join(WORLD), &folder)?;
    let mut server = Server::start(inputs, check.path(), &log)?;
    for step in &world.checks {
        server.step(step)?;
    }
    for count in &world.counts {
        server.count(count)?;
    }
    server.stop()?;

    let [server_sha256, game_data_sha256, java_jar_sha256] = hashes.clone();
    let snapshot = Snapshot {
        world: world.id.into(),
        recipe_sha256,
        server_revision: SUITE.server_revision.clone(),
        server_sha256,
        game_data_sha256,
        java_jar_sha256,
        columns,
        files: hash_tree(&staged.path().join(WORLD))?,
    };
    write_json(&staged.path().join(MANIFEST), &snapshot)?;
    fs::rename(staged.path(), out.join(world.id))?;
    // It moved, so there is nothing left to remove.
    let _ = staged.keep();
    fs::remove_file(log)?;
    Ok(snapshot)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::unastar::tests::fake;

    /// A prepared world and an empty server folder.
    fn prepared() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (worlds, server) = (dir.path().join("worlds"), dir.path().join("server"));
        fs::create_dir(&server).unwrap();
        let inputs = fake::inputs(dir.path());
        prepare(&[Scene::HudUi], &worlds, &inputs).unwrap();
        (dir, worlds, server)
    }

    #[test]
    fn a_prepared_world_is_reused_and_restored_exactly() {
        let (dir, worlds, server) = prepared();
        let names = |dir: &Path| {
            let mut names: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&worlds), ["hud_ui"]);
        let snapshot = Snapshot::open(&worlds, "hud_ui", Scene::HudUi).unwrap();
        assert!(snapshot.files.contains_key("db/000001.ldb"));
        assert!(!snapshot.files.contains_key("db/LOG"));
        assert!(snapshot.files.contains_key("world_resource_packs.json"));
        for _ in 0..2 {
            snapshot.restore(&worlds, &server).unwrap();
            fs::write(server.join("worlds/default/db/new.ldb"), "a visit").unwrap();
        }
        // A second run needs no server.
        let broken = Inputs {
            server: dir.path().join("server.jar"),
            game_data: dir.path().join("data"),
            java_jar: dir.path().join("server.jar"),
        };
        prepare(&[Scene::HudUi], &worlds, &broken).unwrap();
    }

    #[test]
    fn a_changed_snapshot_or_recipe_is_refused() {
        let (_dir, worlds, server) = prepared();
        let snapshot = Snapshot::open(&worlds, "hud_ui", Scene::HudUi).unwrap();
        fs::write(worlds.join("hud_ui/default/db/000001.ldb"), "other").unwrap();
        let error = snapshot.restore(&worlds, &server).unwrap_err().to_string();
        assert!(error.contains("changed since"), "{error}");

        let manifest = worlds.join("hud_ui").join(MANIFEST);
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, text.replace(&snapshot.recipe_sha256, "0")).unwrap();
        let error = Snapshot::open(&worlds, "hud_ui", Scene::HudUi)
            .unwrap_err()
            .to_string();
        assert!(error.contains("another recipe"), "{error}");
        let error = Snapshot::open(&worlds, "tnt_1024", Scene::Tnt1024)
            .unwrap_err()
            .to_string();
        assert!(error.contains("prepare --scenes tnt_1024"), "{error}");
    }

    #[test]
    fn other_inputs_than_those_that_built_the_world_are_named() {
        let (dir, worlds, _) = prepared();
        let snapshot = Snapshot::open(&worlds, "hud_ui", Scene::HudUi).unwrap();
        let mut inputs = Inputs {
            server: dir.path().join("unastar"),
            game_data: dir.path().join("data"),
            java_jar: dir.path().join("server.jar"),
        };
        assert!(snapshot.changed(&inputs).unwrap().is_empty());
        inputs.server = dir.path().join("server.jar");
        fs::write(dir.path().join("data/pack.json"), "[]").unwrap();
        assert_eq!(
            snapshot.changed(&inputs).unwrap(),
            ["server binary", "game data"]
        );
    }

    #[test]
    fn a_world_from_elsewhere_is_never_removed() {
        let (_dir, worlds, server) = prepared();
        let own = server.join("worlds/default/level.dat");
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        fs::write(&own, "precious").unwrap();
        let snapshot = Snapshot::open(&worlds, "hud_ui", Scene::HudUi).unwrap();
        let error = snapshot.restore(&worlds, &server).unwrap_err().to_string();
        assert!(error.contains("Move it away"), "{error}");
        assert_eq!(fs::read_to_string(own).unwrap(), "precious");
    }

    #[test]
    fn a_world_that_cannot_be_published_leaves_no_temporary_folder() {
        let dir = tempfile::tempdir().unwrap();
        let inputs = fake::inputs(dir.path());
        // Something else takes the name while the world is built.
        let taken = "#!/bin/sh\nmkdir -p ../hud_ui/other\n";
        fake::script(
            &inputs.server,
            &fake::SERVER.replacen("#!/bin/sh\n", taken, 1),
        );
        let worlds = dir.path().join("worlds");
        assert!(prepare(&[Scene::HudUi], &worlds, &inputs).is_err());
        let mut names: Vec<_> = fs::read_dir(&worlds)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["hud_ui", "hud_ui.log"]);
    }

    #[test]
    fn a_failed_build_keeps_its_log_and_leaves_no_world() {
        let dir = tempfile::tempdir().unwrap();
        let mut inputs = fake::inputs(dir.path());
        let broken = dir.path().join("broken");
        fake::script(&broken, "#!/bin/sh\necho why it failed\nexit 1\n");
        inputs.server = broken;
        let worlds = dir.path().join("worlds");
        let error = prepare(&[Scene::HudUi], &worlds, &inputs).unwrap_err();
        assert!(
            format!("{error:#}").contains("Read hud_ui.log"),
            "{error:#}"
        );
        assert_eq!(fs::read_dir(&worlds).unwrap().count(), 1);
        let log = fs::read_to_string(worlds.join("hud_ui.log")).unwrap();
        assert!(log.contains("why it failed"), "{log}");
    }
}
