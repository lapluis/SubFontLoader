use anyhow::Result;
use argh::FromArgs;
use sub_font_loader::font_loader;

/// list font families currently visible through Windows GDI
#[derive(Debug, FromArgs)]
struct Cli {
    /// optional case-insensitive substring filter
    #[argh(positional)]
    filter: Option<String>,

    /// include GDI vertical font aliases whose names start with @
    #[argh(switch)]
    include_vertical: bool,
}

fn main() -> Result<()> {
    let cli: Cli = argh::from_env();
    let families = font_loader::enumerate_font_families(cli.include_vertical)?;
    let filter = cli.filter.as_ref().map(|value| value.to_lowercase());
    let mut printed = 0usize;

    for family in &families {
        if let Some(filter) = &filter
            && !family.to_lowercase().contains(filter)
        {
            continue;
        }

        println!("{family}");
        printed += 1;
    }

    if filter.is_some() {
        eprintln!(
            "Printed {printed} matching font family/families out of {} visible family/families.",
            families.len()
        );
    } else {
        eprintln!("Printed {printed} visible font family/families.");
    }

    Ok(())
}
