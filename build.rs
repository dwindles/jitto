fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let mut res = winresource::WindowsResource::new();
    res.set_icon_with_id("assets/icon.ico", "1");
    res.set("ProductName", "Jitto");
    res.set("FileDescription", "Jitto, a coding agent");
    res.set("CompanyName", "holdonquietly");
    if let Err(e) = res.compile() {
        println!("cargo:warning=no icon resource: {e}");
    }
}
