use securevault::update::{UpdateError, install};
use std::path::PathBuf;

fn run() -> Result<(), UpdateError> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or(UpdateError::Metadata)?;
    let path = PathBuf::from(args.next().ok_or(UpdateError::Metadata)?);
    if args.next().is_some() || !path.is_absolute() {
        return Err(UpdateError::Metadata);
    }
    if mode == "--request" {
        let request = install::read_request(&path)?;
        let receipt = install::install_verified(&request)?;
        if receipt.restart {
            let mut identity = request.identity;
            identity.installed = Some(receipt.installed);
            let executable = install::installed_executable(&identity);
            std::process::Command::new(executable)
                .spawn()
                .map_err(|_| UpdateError::Install)?;
        }
        Ok(())
    } else if mode == "--recover" {
        install::recover_after_parent(&path)?;
        let identity = install::load_identity(&path)?;
        if identity.installed.is_some() {
            install::validate_identity(&identity)?;
            std::process::Command::new(install::installed_executable(&identity))
                .spawn()
                .map_err(|_| UpdateError::Install)?;
        }
        Ok(())
    } else {
        Err(UpdateError::Metadata)
    }
}
fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
