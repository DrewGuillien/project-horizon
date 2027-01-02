param(
    [switch]$Fast
)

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

function Resolve-RustLld {
    if ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER) {
        return
    }
    $rustcCmd = Get-Command rustc -ErrorAction SilentlyContinue
    if (-not $rustcCmd) {
        $fallback = Join-Path $env:USERPROFILE ".cargo\bin\rustc.exe"
        if (Test-Path $fallback) {
            $rustcExe = $fallback
        } else {
            return
        }
    } else {
        $rustcExe = $rustcCmd.Source
    }

    $sysroot = (& $rustcExe --print sysroot 2>$null)
    if (-not $sysroot) {
        return
    }
    $rustLld = Join-Path $sysroot.Trim() "lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe"
    if (Test-Path $rustLld) {
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $rustLld
        Write-Host "Using bundled rust-lld linker: $rustLld"
    }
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
    $stepWatch = [System.Diagnostics.Stopwatch]::StartNew()
    & $CargoExe @CargoArgs
    $exitCode = $LASTEXITCODE
    $stepWatch.Stop()
    Write-Host ("    ({0:0.00}s)" -f $stepWatch.Elapsed.TotalSeconds)
    if ($exitCode -ne 0) {
        throw "Gate check failed (exit $exitCode): cargo $($CargoArgs -join ' ')"
    }
}

$totalWatch = [System.Diagnostics.Stopwatch]::StartNew()
$cargoExe = Resolve-CargoExe
Ensure-MsvcLinker
Resolve-RustLld

Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("fmt", "--all", "--", "--check")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("clippy", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("clippy", "--no-default-features", "--all-targets", "--", "-D", "warnings")
Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("test", "--lib", "--bins", "--tests")
if (-not $Fast) {
    Invoke-GateStep -CargoExe $cargoExe -CargoArgs @("test", "--no-default-features", "--lib", "--bins", "--tests")
} else {
    Write-Host "==> skipping --no-default-features tests (-Fast mode)"
}

$totalWatch.Stop()
if ($Fast) {
    Write-Host ("Fast local checks passed in {0:0.00}s." -f $totalWatch.Elapsed.TotalSeconds)
} else {
    Write-Host ("All local pre-flight checks passed in {0:0.00}s." -f $totalWatch.Elapsed.TotalSeconds)
}
