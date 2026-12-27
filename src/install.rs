//! Aplicar una versión ya descargada y verificada.

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use crate::catalog::{self, App, Kind};
use crate::detect::Copy;
use crate::release::Form;

const ZED_HELPER: &str = "tools/auto_update_helper.exe";
const MAX_EXE: u64 = 1 << 30;

fn command(program: &Path, args: &[OsString]) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn run(program: &Path, args: &[OsString]) -> Result<ExitStatus, String> {
    command(program, args).status().map_err(|e| match e.raw_os_error() {
        Some(740) => t!("El instalador pide permiso de administrador. Descárgalo desde la página de la versión.").into(),
        _ => tf!("No pude abrir el instalador: {0}", e),
    })
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(Into::into).collect()
}

/// Sustituye `exe` sin que falte en ningún momento: copia al lado, aparta el anterior y renombra.
/// El anterior queda como `.anterior`.
fn swap(exe: &Path, fill: impl FnOnce(&mut fs::File) -> Result<(), String>) -> Result<(), String> {
    let beside = |extension: &str| {
        let mut name = exe.file_name().unwrap_or_default().to_owned();
        name.push(extension);
        exe.with_file_name(name)
    };
    let (new, old) = (beside(".nuevo"), beside(".anterior"));
    let failed = |e: std::io::Error| tf!("No pude escribir en {0}: {1}", exe.parent().unwrap_or(exe).display(), e);
    let written = fs::File::create(&new).map_err(failed).and_then(|mut file| {
        fill(&mut file)?;
        file.sync_all().map_err(failed)
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&new);
        return Err(e);
    }
    if exe.exists() {
        let _ = fs::remove_file(&old);
        if let Err(e) = fs::rename(exe, &old) {
            let _ = fs::remove_file(&new);
            return Err(failed(e));
        }
    }
    fs::rename(&new, exe).map_err(|e| {
        let _ = fs::rename(&old, exe);
        let _ = fs::remove_file(&new);
        failed(e)
    })
}

fn swap_with(exe: &Path, file: &Path) -> Result<(), String> {
    swap(exe, |to| {
        let mut from = fs::File::open(file).map_err(|e| tf!("No se encontró la descarga: {0}", e))?;
        std::io::copy(&mut from, to).map(drop).map_err(|e| tf!("No pude copiar la versión nueva: {0}", e))
    })
}

/// Saca del zip solo el ejecutable, como hace la propia app. Los datos de la portable no se tocan.
fn swap_from_zip(exe: &Path, file: &Path, name: &str) -> Result<(), String> {
    let odd = t!("El zip no trae lo que esperaba.");
    swap(exe, |to| {
        let from = fs::File::open(file).map_err(|e| tf!("No se encontró la descarga: {0}", e))?;
        let mut zip = zip::ZipArchive::new(from).map_err(|_| odd)?;
        let mut entry = zip.by_name(name).map_err(|_| odd)?;
        let size = entry.size();
        let (mut got, mut buffer) = (0, vec![0; 128 << 10]);
        loop {
            let n = entry.read(&mut buffer).map_err(|_| odd)?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > MAX_EXE {
                return Err(odd.into());
            }
            to.write_all(&buffer[..n]).map_err(|e| tf!("No pude copiar la versión nueva: {0}", e))?;
        }
        if got == size && got > 0 { Ok(()) } else { Err(odd.into()) }
    })
}

/// Carpeta de las apps de un solo archivo, si no se eligió otra.
pub fn programs() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.data_local_dir().join("Programs"))
}

/// Dónde se deja una app de un solo archivo que aún no está en el equipo. Nunca pisa un programa ajeno.
fn home(app: &App, base: Option<&Path>) -> Result<PathBuf, String> {
    let base = base.map(Path::to_owned).or_else(programs).ok_or(t!("No encontré dónde guardarla."))?;
    let clean = |text: &str| text.chars().filter(|c| c.is_alphanumeric() || " -_.".contains(*c)).collect::<String>();
    let owner = app.repo.split('/').next().unwrap_or_default();
    let places = [clean(&app.name), format!("{} ({})", clean(&app.name), clean(owner))].map(|f| base.join(f).join(&app.exe));
    let free = places.iter().find(|p| !p.exists()).cloned();
    free.ok_or_else(|| tf!("Ya hay un programa en {0}. Elígelo como copia portable o muévelo.", places[1].display()))
}

/// Comprueba que una carpeta elegida sirve para colocar apps.
pub fn check_folder(dir: &Path) -> Result<(), String> {
    let text = dir.to_string_lossy();
    if !dir.is_absolute() || text.starts_with(r"\\") || crate::system::is_remote(dir) {
        return Err(t!("Elige una carpeta de este equipo, no una de red.").into());
    }
    if dir.parent().is_none() {
        return Err(t!("Elige una carpeta, no la unidad entera.").into());
    }
    let system = ["ProgramFiles", "ProgramFiles(x86)", "SystemRoot"].into_iter().filter_map(std::env::var_os);
    if system.map(PathBuf::from).any(|s| crate::system::inside(dir, &s)) {
        return Err(t!("Esa carpeta es de Windows y pide administrador. Elige otra.").into());
    }
    let probe = dir.join(".solera-prueba");
    fs::write(&probe, "")
        .and_then(|()| fs::remove_file(&probe))
        .map_err(|e| tf!("No pude escribir en {0}: {1}", dir.display(), e))
}

pub fn open_folder(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| tf!("No pude crear su carpeta: {0}", e))?;
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("explorer.exe");
        // Entre comillas siempre: el Explorador corta las rutas en las comas.
        command.raw_arg(format!("\"{}\"", dir.display()));
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(dir);
        command
    };
    command.spawn().map(drop).map_err(|e| tf!("No pude abrirla: {0}", e))
}

/// Tipo real del archivo. Un instalador añadido por el usuario se reconoce al descargarlo.
pub fn kind(app: &App, file: &Path) -> Kind {
    if app.kind != Kind::Visible {
        return app.kind;
    }
    let mut start = Vec::new();
    let read = fs::File::open(file).and_then(|f| f.take(4 << 20).read_to_end(&mut start));
    if read.is_ok() { catalog::sniff(&start) } else { Kind::Visible }
}

/// Devuelve el ejecutable cuando se colocó un archivo suelto, para recordarlo.
pub fn apply(app: &App, copy: Option<&Copy>, file: &Path, base: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let portable = copy.filter(|c| c.form == Form::Portable);
    let kind = kind(app, file);
    let status = match (kind, portable) {
        (Kind::Portable, _) => {
            let exe = portable.map_or_else(|| home(app, base), |c| Ok(c.exe.clone()))?;
            if let Some(dir) = exe.parent() {
                fs::create_dir_all(dir).map_err(|e| tf!("No pude crear su carpeta: {0}", e))?;
            }
            swap_with(&exe, file)?;
            return Ok(Some(exe));
        }
        (Kind::Velopack, _) => match copy {
            // El `Update.exe` de la app cambia solo la carpeta `current`, esté instalada o sea portable.
            Some(copy) => {
                let mut list = args(&["--silent", "apply", "--norestart", "--package"]);
                list.push(file.into());
                run(&copy.root.join("Update.exe"), &list)?
            }
            None => run(file, &args(&["--silent"]))?,
        },
        (_, Some(copy)) if file.extension().is_some_and(|x| x == "zip") => {
            swap_from_zip(&copy.exe, file, &app.exe)?;
            return Ok(None);
        }
        (_, Some(_)) => return Err(t!("Esta copia es portable y ese archivo es un instalador. No la toco.").into()),
        // Igual que su propio actualizador: prepara los archivos aparte y su ayudante los cambia de una vez.
        (Kind::Inno, None) if app.id == "zed" && copy.is_some_and(|c| c.root.join(ZED_HELPER).is_file()) => {
            let root = copy.map(|c| c.root.clone()).unwrap_or_default();
            let staged = run(file, &args(&["/VERYSILENT", "/update=true", "/MERGETASKS=!desktopicon"]))?;
            if !staged.success() {
                return Err(tf!("El instalador terminó con el código {0}.", staged.code().unwrap_or(-1)));
            }
            let done = run(&root.join(ZED_HELPER), &args(&["--launch", "false"]))?;
            if root.join("install").join("Zed.exe").exists() {
                return Err(t!("Zed no pudo cambiar sus archivos. Sigue la versión anterior.").into());
            }
            done
        }
        (Kind::Inno, None) => {
            // Nunca cierra una app abierta: si algo la está usando, falla y deja la versión anterior.
            let mut list = args(&["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCLOSEAPPLICATIONS"]);
            list.push(if copy.is_some_and(|c| c.machine) { "/ALLUSERS" } else { "/CURRENTUSER" }.into());
            if let Some(copy) = copy.filter(|c| !c.root.as_os_str().is_empty()) {
                let mut dir = OsString::from("/DIR=");
                dir.push(copy.root.as_os_str().to_string_lossy().trim_end_matches('\\'));
                list.push(dir);
            }
            list.extend(app.args.iter().map(Into::into));
            run(file, &list)?
        }
        (Kind::Nsis, None) => run(file, &args(&["/S"]))?,
        (Kind::Msi, None) => {
            run(Path::new("msiexec.exe"), &[args(&["/i"]), vec![file.into()], args(&["/qb", "/norestart"])].concat())?
        }
        (Kind::Visible, None) => run(file, &[])?,
    };
    // 3010 es el «hecho, falta reiniciar» de Windows Installer.
    if status.success() || (kind == Kind::Msi && status.code() == Some(3010)) {
        Ok(None)
    } else {
        Err(tf!("El instalador terminó con el código {0}.", status.code().unwrap_or(-1)))
    }
}

pub fn open(exe: &Path) -> Result<(), String> {
    let mut command = Command::new(exe);
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    command.spawn().map(drop).map_err(|e| tf!("No pude abrirla: {0}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("solera-inst-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_single_exe_is_swapped_and_the_old_one_kept() {
        let dir = folder("exe");
        let (exe, file) = (dir.join("a.exe"), dir.join("descarga"));
        fs::write(&exe, "vieja").unwrap();
        fs::write(&file, "nueva").unwrap();
        swap_with(&exe, &file).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "nueva");
        assert_eq!(fs::read_to_string(dir.join("a.exe.anterior")).unwrap(), "vieja");
        assert!(swap_with(&exe, &dir.join("no")).is_err());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "nueva", "un fallo la deja como estaba");
        assert!(!dir.join("a.exe.nuevo").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_portable_only_changes_its_program() {
        let dir = folder("zip");
        let (exe, file) = (dir.join("ytm-rs.exe"), dir.join("aeri.zip"));
        fs::write(&exe, "vieja").unwrap();
        fs::write(dir.join("portable.txt"), "mío").unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(&file).unwrap());
        for (name, text) in [("ytm-rs.exe", "nueva"), ("portable.txt", "del zip")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let app = catalog::builtin().into_iter().find(|a| a.id == "aeri").unwrap();
        let copy = Copy { version: "0.4.0".into(), form: Form::Portable, root: dir.clone(), exe: exe.clone(), machine: false };
        apply(&app, Some(&copy), &file, None).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "nueva");
        assert_eq!(fs::read_to_string(dir.join("portable.txt")).unwrap(), "mío");
        let setup = dir.join("aeri-setup-0.5.0.exe");
        fs::write(&setup, "x").unwrap();
        assert!(apply(&app, Some(&copy), &setup, None).unwrap_err().contains("portable"));
        fs::remove_dir_all(dir).unwrap();
    }
}
