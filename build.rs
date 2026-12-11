fn main() {
    // Embed the Noda icon and DPI/manifest into the PE resource section.
    // eframe's runtime viewport icon is still used for the live window, but
    // Explorer and the taskbar read the executable's resource directory.
    #[cfg(windows)]
    let _ = embed_resource::compile("assets/noda.rc", embed_resource::NONE);
}
