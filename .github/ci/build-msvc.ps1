param([string[]]$CargoArguments = @('--workspace'))

$ErrorActionPreference = 'Stop'
$workspace = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$cargoHome = (Resolve-Path -LiteralPath $cargoHome).Path

# Cargo remaps Rust sources. MSVC expands __FILE__ separately in native dependencies.
$fileSystem = New-Object -ComObject Scripting.FileSystemObject
$maps = foreach ($entry in @(
    @{ Root = $cargoHome; Prefix = '/cargo' }
    @{ Root = $workspace; Prefix = '.' }
)) {
    $short = $fileSystem.GetFolder($entry.Root).ShortPath
    foreach ($path in @($entry.Root, $short) | Where-Object { $_ } | Select-Object -Unique) {
        '"/pathmap:{0}={1}"' -f $path, $entry.Prefix
    }
}
$previous = $env:CL
try {
    $env:CL = (@($previous, '/experimental:deterministic') + $maps -join ' ').Trim()
    cargo build --release --locked @CargoArguments
    if ($LASTEXITCODE) { throw "Optimized build failed with exit code $LASTEXITCODE" }
} finally {
    $env:CL = $previous
}
