//! Fluid names from the lang (`fluid_type.<mod>.<name>`, vanilla's by its block).

/// `formic_acid` as "Formic Acid", for a fluid its lang doesn't name.
fn prettified(path: &str) -> String {
    path.split('_')
        .map(|w| {
            w.chars().next().map_or(String::new(), |c| {
                c.to_uppercase().chain(w.chars().skip(1)).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A fluid's name key and the words it falls back to: NeoForge's `FluidType` description id is
/// `fluid_type.<namespace>.<path>`; vanilla's own fluids are named by their block,
/// `block.<namespace>.<path>`, else the path in words.
fn name_parts(fluid: &str) -> (String, String) {
    let (ns, path) = fluid.split_once(':').unwrap_or(("minecraft", fluid));
    let fallback = crate::lang::get_or(&format!("block.{ns}.{path}"), &prettified(path));
    (format!("fluid_type.{ns}.{path}"), fallback)
}

/// Fluid `fluid`'s name as the lang names it, else its path in words.
pub fn fluid_name(fluid: &str) -> String {
    let (key, fallback) = name_parts(fluid);
    crate::lang::get_or(&key, &fallback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unnamed_mod_fluid_falls_back_to_its_path_in_words() {
        assert_eq!(fluid_name("minecraft:water"), "Water");
        assert_eq!(fluid_name("mymod:formic_acid"), "Formic Acid");
    }
}
