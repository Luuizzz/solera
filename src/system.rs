//! Lo que Windows sabe de las demás apps. Solo lee: el registro de programas instalados y la lista de procesos.

use std::path::{Path, PathBuf};

/// Una entrada de «Aplicaciones instaladas».
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub exe: PathBuf,
    /// Instalada para todos los usuarios: cambiarla pide administrador.
    pub machine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    /// En minúsculas.
    pub name: String,
    /// `None` si Windows no deja verla.
    pub path: Option<PathBuf>,
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};

    use super::{Entry, Process};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn text(wide: &[u16]) -> String {
        String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
    }

    fn value(key: HKEY, sub: &str, name: &str) -> Option<String> {
        let mut data = vec![0_u16; 2048];
        let mut size = (data.len() * 2) as u32;
        // SAFETY: `size` es el tamaño real del destino. La función garantiza el cero final.
        let code = unsafe {
            RegGetValueW(
                key,
                wide(sub).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        (code == ERROR_SUCCESS).then(|| text(&data)).filter(|t| !t.is_empty())
    }

    /// Ejecutable de «"C:\x\app.exe",0» o de una línea con argumentos entre comillas.
    pub fn exe_of(text: &str) -> PathBuf {
        let path = match text.trim().strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or(rest),
            None => text.rsplit_once(',').filter(|(_, n)| n.trim().parse::<i32>().is_ok()).map_or(text, |(p, _)| p),
        };
        path.trim().into()
    }

    pub fn installed() -> Vec<Entry> {
        const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
        let mut found = Vec::new();
        for (root, view) in [(HKEY_CURRENT_USER, 0), (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY), (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY)]
        {
            let mut key: HKEY = null_mut();
            // SAFETY: la clave se cierra al terminar y los tamaños son los reales.
            unsafe {
                if RegOpenKeyExW(root, wide(UNINSTALL).as_ptr(), 0, KEY_READ | view, &mut key) != ERROR_SUCCESS {
                    continue;
                }
                for index in 0.. {
                    let mut name = [0_u16; 256];
                    let mut length = name.len() as u32;
                    if RegEnumKeyExW(key, index, name.as_mut_ptr(), &mut length, null(), null_mut(), null_mut(), null_mut())
                        != ERROR_SUCCESS
                    {
                        break;
                    }
                    let sub = text(&name);
                    let read = |name: &str| value(key, &sub, name);
                    let Some(version) = read("DisplayVersion") else { continue };
                    let exe = read("DisplayIcon").map(|t| exe_of(&t)).unwrap_or_default();
                    let dir = read("InstallLocation").map(|t| PathBuf::from(t.trim_matches('"')));
                    let dir = dir.or_else(|| exe.parent().map(Path::to_owned)).unwrap_or_default();
                    let name = read("DisplayName").unwrap_or_default();
                    found.push(Entry { key: sub, name, version, dir, exe, machine: root == HKEY_LOCAL_MACHINE });
                }
                RegCloseKey(key);
            }
        }
        found
    }

    /// Ruta con la que una app se inicia con Windows.
    pub fn starts_at_login(name: &str) -> Option<PathBuf> {
        value(HKEY_CURRENT_USER, "Software\\Microsoft\\Windows\\CurrentVersion\\Run", name).map(|t| exe_of(&t))
    }

    fn path_of(pid: u32) -> Option<PathBuf> {
        let mut buffer = vec![0_u16; 2048];
        let mut length = buffer.len() as u32;
        // SAFETY: el identificador se cierra una sola vez y el tamaño es el real.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length);
            CloseHandle(process);
            (ok != 0).then(|| String::from_utf16_lossy(&buffer[..length as usize]).into())
        }
    }

    pub fn processes() -> Option<Vec<Process>> {
        let mut found = Vec::new();
        // SAFETY: la entrada declara su tamaño y el identificador se cierra una sola vez.
        unsafe {
            let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if list == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..std::mem::zeroed() };
            let mut more = Process32FirstW(list, &mut entry);
            while more != 0 {
                found.push(Process { name: text(&entry.szExeFile).to_lowercase(), path: path_of(entry.th32ProcessID) });
                more = Process32NextW(list, &mut entry);
            }
            CloseHandle(list);
        }
        (!found.is_empty()).then_some(found)
    }

    /// Versión que lleva escrita un `.exe` en sus propiedades.
    pub fn file_version(path: &Path) -> Option<String> {
        let path = wide(path.to_str()?);
        // SAFETY: Windows escribe como mucho `size` bytes y el puntero devuelto apunta dentro de `data`.
        unsafe {
            let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
            let mut data = vec![0_u64; (size as usize).div_ceil(8)];
            if size == 0 || GetFileVersionInfoW(path.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let (mut info, mut length) = (null_mut(), 0);
            let ok = VerQueryValueW(data.as_ptr().cast(), wide("\\").as_ptr(), &mut info, &mut length);
            if ok == 0 || (length as usize) < size_of::<VS_FIXEDFILEINFO>() {
                return None;
            }
            let info = std::ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>());
            let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
            let parts = [high >> 16, high & 0xffff, low >> 16, low & 0xffff];
            let shown = if parts[3] == 0 { &parts[..3] } else { &parts[..] };
            Some(shown.iter().map(u32::to_string).collect::<Vec<_>>().join("."))
        }
    }
}

/// En otros sistemas no hay nada que detectar. Sirve para desarrollar la interfaz.
#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    use super::{Entry, Process};

    pub fn installed() -> Vec<Entry> {
        let Some(list) = std::env::var("SOLERA_INSTALADAS").ok().filter(|_| cfg!(feature = "pruebas")) else { return Vec::new() };
        let entry = |line: &str| {
            let (key, version) = line.split_once('=')?;
            Some(Entry { key: key.into(), version: version.into(), dir: format!("/{key}").into(), ..Entry::default() })
        };
        list.split(';').filter_map(entry).collect()
    }

    pub fn starts_at_login(_: &str) -> Option<PathBuf> {
        None
    }

    pub fn processes() -> Option<Vec<Process>> {
        Some(Vec::new())
    }

    pub fn file_version(_: &Path) -> Option<String> {
        None
    }
}

pub use imp::{file_version, installed, processes, starts_at_login};

/// El propio ejecutable. Se recuerda al empezar, porque al actualizarse cambia de nombre.
pub fn me() -> &'static Path {
    static ME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ME.get_or_init(|| std::env::current_exe().unwrap_or_default())
}

/// Unidad de red con letra, como `Z:`. Puede no estar cuando toca actualizar.
#[cfg(windows)]
pub fn is_remote(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const REMOTE: u32 = 4;
    let Some(root) = path.ancestors().last() else { return false };
    let wide: Vec<u16> = root.to_string_lossy().encode_utf16().chain([0]).collect();
    // SAFETY: `wide` acaba en cero y vive durante la llamada.
    unsafe { GetDriveTypeW(wide.as_ptr()) == REMOTE }
}

#[cfg(not(windows))]
pub fn is_remote(_: &Path) -> bool {
    false
}

fn parts(path: &Path) -> Vec<String> {
    let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
    text.trim_start_matches("\\\\?\\").split('\\').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

/// Compara rutas de Windows sin distinguir mayúsculas y por carpetas completas.
pub fn inside(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (parts(path), parts(dir));
    !dir.is_empty() && path.starts_with(&dir)
}

/// Si queda algo abierto de la copia que vive en `dir`. En la duda, cuenta como abierta.
pub fn is_running(processes: &[Process], dir: &Path, exe: &str) -> bool {
    processes.iter().any(|p| match &p.path {
        Some(path) => inside(path, dir),
        None => !exe.is_empty() && p.name == exe.to_lowercase(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_compared_whole() {
        assert!(inside(Path::new(r"C:\Users\J\AppData\Local\Zed\Zed.exe"), Path::new(r"c:\users\j\appdata\local\zed\")));
        assert!(!inside(Path::new(r"C:\Apps\Zed Preview\Zed.exe"), Path::new(r"C:\Apps\Zed")));
        assert!(!inside(Path::new(r"C:\x.exe"), Path::new("")));
    }

    #[test]
    fn another_copy_does_not_count_as_running() {
        let process = |path: Option<&str>| Process { name: "zed.exe".into(), path: path.map(Into::into) };
        let dir = Path::new(r"C:\Apps\Zed");
        assert!(is_running(&[process(Some(r"C:\Apps\Zed\bin\zed.exe"))], dir, "Zed.exe"));
        assert!(!is_running(&[process(Some(r"D:\Otra\zed.exe"))], dir, "Zed.exe"));
        assert!(is_running(&[process(None)], dir, "Zed.exe"));
    }
}
