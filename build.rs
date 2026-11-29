fn main() {
    println!("cargo:rerun-if-changed=chocola.ico");
    println!("cargo:rerun-if-changed=chocola_icon.png");
    let mut res = winres::WindowsResource::new();
    res.set_icon("chocola.ico");
    res.set("ProductName", "Chocola");
    res.set("FileDescription", "Chocola - VRChat OSC Toolkit");
    res.set("CompanyName", "Aayuri");
    res.set("LegalCopyright", "Copyright (c) Aayuri");
    res.set("OriginalFilename", "Chocola.exe");
    res.set("InternalName", "Chocola");
    res.compile().unwrap();
}
