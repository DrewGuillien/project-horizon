$ErrorActionPreference = "Stop"

function Resolve-CargoExe {
    $cmd = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cmd) {
        return $cmd.Source
    }
    $fallback = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path $fallback) {
        $cargoDir = Split-Path $fallback -Parent
        $env:PATH = "$cargoDir;$env:PATH"
        return $fallback
    }
    throw "cargo.exe not found on PATH or at $fallback"
}

function Ensure-MsvcLinker {
    if (Get-Command link.exe -ErrorAction SilentlyContinue) {
        return
    }

    $vcvars = $null
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $installPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($installPath) {
            $candidate = Join-Path $installPath "VC\Auxiliary\Build\vcvars64.bat"
            if (Test-Path $candidate) {
                $vcvars = $candidate
            }
        }
    }

    if (-not $vcvars) {
        $searchRoots = @(${env:ProgramFiles}, ${env:ProgramFiles(x86)}) | Where-Object { $_ }
        foreach ($root in $searchRoots) {
            $pattern = Join-Path $root "Microsoft Visual Studio\*\*\VC\Auxiliary\Build\vcvars64.bat"
            $found = Get-Item -Path $pattern -ErrorAction SilentlyContinue |
                Sort-Object FullName -Descending |
                Select-Object -First 1
            if ($found) {
                $vcvars = $found.FullName
                break
            }
        }
    }

    if (-not $vcvars) {
        throw "MSVC link.exe not found on PATH and vcvars64.bat could not be located."
    }

    $envLines = cmd.exe /d /c "`"$vcvars`" >nul 2>&1 && set"
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to initialize MSVC environment from $vcvars"
    }
    foreach ($line in $envLines) {
        $idx = $line.IndexOf('=')
        if ($idx -gt 0) {
            $name = $line.Substring(0, $idx)
            $value = $line.Substring($idx + 1)
            [System.Environment]::SetEnvironmentVariable($name, $value, "Process")
        }
    }
}

function Invoke-GateStep {
    param(
        [Parameter(Mandatory = $true)][string]$CargoExe,
        [Parameter(Mandatory = $true)][string[]]$CargoArgs
    )
    Write-Host "==> cargo $($CargoArgs -join ' ')"
    & $CargoExe @CargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "Gate check failed (exit $LASTEXITCODE): cargo $($CargoArgs -join ' ')"
    }
}

$cargoExe = Resolve-CargoExe
Ensure-MsvcLinker

Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("fmt", "--all", "--", "--check")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("clippy", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("clippy", "--no-default-features", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("test", "--workspace")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("test", "--no-default-features", "--workspace")

Write-Host "All local pre-flight checks passed."
