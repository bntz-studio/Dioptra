# Genera instalador\Dioptra-Instalador.exe y su suma SHA-256.
# - Incluye la biblioteca de C, para que funcione en un Windows recien instalado.
# - Quita del ejecutable las rutas de este PC, que llevan el nombre de usuario.
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$previous = $env:CARGO_ENCODED_RUSTFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @('-Ctarget-feature=+crt-static', "--remap-path-prefix=$env:USERPROFILE=~") -join [char]0x1f
try { cargo build --release --locked --bin dioptra } finally { $env:CARGO_ENCODED_RUSTFLAGS = $previous }
if ($LASTEXITCODE -ne 0) { throw 'No se pudo compilar' }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
$built = Join-Path $target 'release\dioptra.exe'
$content = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($built))
if ($content.IndexOf($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw 'El ejecutable contiene rutas personales' }
if ($content.IndexOf('VCRUNTIME140', [StringComparison]::OrdinalIgnoreCase) -ge 0) { throw 'El ejecutable depende de VCRUNTIME140.dll' }

New-Item -ItemType Directory -Force instalador | Out-Null
$out = 'instalador\Dioptra-Instalador.exe'
Copy-Item $built $out -Force
$hash = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText((Join-Path (Get-Location) "$out.sha256"), "$hash  Dioptra-Instalador.exe`n")
"$out  $((Get-Item $out).Length) bytes  $hash"
