//! Spanish catalogue. Sorted by key in **byte order** and without duplicates (a test checks
//! both); the value keeps exactly the `{N}` holes of its key. Native names (`Français`) and
//! technical names are not translated.

/// `(English key, Spanish text)`.
pub static ES: &[(&str, &str)] = &[
    ("Layout", "Distribución de teclado"),
    ("Try it", "Pruébalo"),
    ("Type here to test the layout", "Escribe aquí para probar la distribución"),
];
