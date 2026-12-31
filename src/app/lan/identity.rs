//! The public device label belongs to this installation. It is not a
//! workspace key, and browsing nearby devices must not rewrite preferences.
use super::*;

pub(super) fn default_name() -> String {
    const FIRST: [&str; 32] = [
        "Golden",
        "Sleepy",
        "Vanilla",
        "Cinnamon",
        "Honey",
        "Maple",
        "Sunny",
        "Peach",
        "Cozy",
        "Toasty",
        "Happy",
        "Cocoa",
        "Crispy",
        "Fluffy",
        "Hazelnut",
        "Lemon",
        "Caramel",
        "Cherry",
        "Almond",
        "Berry",
        "Little",
        "Sugar",
        "Velvet",
        "Ginger",
        "Apple",
        "Apricot",
        "Merry",
        "Poppy",
        "Pistachio",
        "Coconut",
        "Mocha",
        "Plum",
    ];
    const SECOND: [&str; 32] = [
        "Croissant",
        "Muffin",
        "Biscuit",
        "Roll",
        "Bun",
        "Tart",
        "Cookie",
        "Pie",
        "Danish",
        "Scone",
        "Waffle",
        "Pancake",
        "Pretzel",
        "Cake",
        "Loaf",
        "Churro",
        "Twist",
        "Donut",
        "Bagel",
        "Brownie",
        "Brioche",
        "Macaron",
        "Cupcake",
        "Crumpet",
        "Baguette",
        "Soufflé",
        "Shortbread",
        "Eclair",
        "Babka",
        "Puff",
        "Biscotti",
        "Crepe",
    ];
    let bytes = crate::model::new_id().into_bytes();
    format!(
        "{} {}",
        FIRST[bytes[0] as usize % FIRST.len()],
        SECOND[bytes[1] as usize % SECOND.len()]
    )
}

fn name_file(_store: &Store) -> Result<PathBuf> {
    #[cfg(test)]
    let dir = _store.path().parent().map(Path::to_owned);
    #[cfg(not(test))]
    let dir = sync::paths::state_dir();
    Ok(dir
        .context("Missing local state directory")?
        .join("device-name"))
}

fn write(path: &Path, name: &str, replace: bool) -> Result<()> {
    let dir = path.parent().context("Missing device name directory")?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(name.as_bytes())?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else if let Err(e) = file.persist_noclobber(path)
        && e.error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    Ok(())
}

pub(super) fn rename(store: &Store, name: &str) -> Result<()> {
    write(&name_file(store)?, name, true)
}

pub(super) fn load(store: &Store) -> Result<String> {
    let path = name_file(store)?;
    if !path.try_exists()? {
        write(&path, &default_name(), false)?;
    }
    read(&path)
}

pub(super) fn existing(store: &Store) -> Option<String> {
    read(&name_file(store).ok()?).ok()
}

fn read(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut name = String::new();
    fs::File::open(path)?.take(97).read_to_string(&mut name)?;
    ensure!(sync::valid_device_name(&name), "Invalid device name.");
    Ok(name)
}

#[test]
fn new_workspaces_share_the_installation_label_without_enabling_sync() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (first, _, _) = Store::open(&dir.path().join("one"))?;
    let (second, _, _) = Store::open(&dir.path().join("two"))?;
    let name = load(&first)?;
    assert_eq!(name.split_whitespace().count(), 2);
    assert_eq!(name, load(&second)?);
    rename(&second, "Tea Cake")?;
    assert_eq!(load(&first)?, "Tea Cake");
    assert!(first.lan_settings()?.is_none() && second.lan_settings()?.is_none());
    Ok(())
}
