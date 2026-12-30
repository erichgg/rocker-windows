# Installs or updates Rocker from the latest public release. See the PowerShell instructions in README.md.
# It downloads the program from the newest release on GitHub, checks it against the SHA-256 hash GitHub has for it, and runs the
# installer that's in it. Windows asks once, because the program goes in Program Files. The download is deleted at the end.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Windows PowerShell downloads many times slower while it draws its progress bar.
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Rocker needs a 64-bit Windows.' }
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $folder = Join-Path ([IO.Path]::GetTempPath()) ('rocker-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($folder)
    try {
        # GitHub's own number for this repository, so the script keeps working if the repository is renamed.
        $release = Invoke-RestMethod 'https://api.github.com/repositories/1515517163/releases/latest' -UseBasicParsing
        $file = @($release.assets | Where-Object { $_.name -match '^rocker-windows-[0-9.]+-x64\.zip$' })
        if ($file.Count -ne 1 -or $file[0].digest -notmatch '^sha256:[0-9a-f]{64}$') { throw "The newest release doesn't have one download for Windows x64 with a hash. Nothing was installed." }
        $name = $file[0].name
        Write-Host "Downloading $name"
        $zip = Join-Path $folder $name
        Invoke-WebRequest $file[0].browser_download_url -OutFile $zip -UseBasicParsing
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $file[0].digest.Substring(7)) { throw "The download doesn't match its SHA-256 hash. Nothing was installed. Try again." }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $folder 'rocker')
        # The new source can be available before the matching release becomes latest.
        $hasMap = Test-Path -LiteralPath (Join-Path $folder 'rocker\app\target\release\Rocker Map.exe') -PathType Leaf
        if (-not $hasMap -and [version]($name -replace '^rocker-windows-|-x64\.zip$', '') -ge [version]'0.5.0') {
            throw 'This download is missing Rocker Map. Nothing was installed.'
        }
        # A 32-bit PowerShell would put it in the wrong Program Files, so this asks for the 64-bit one.
        $system = if ([Environment]::Is64BitProcess) { 'System32' } else { 'Sysnative' }
        & "$env:SystemRoot\$system\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File (Join-Path $folder 'rocker\app\install.ps1') -NoBuild | Out-Host
        if ($LASTEXITCODE -eq 0) {
            Write-Host "Rocker is ready. It's by the clock and in the Start menu."
            if ($hasMap) { Write-Host 'Find Map, Library, Roadmap, and Calendar in Rocker or the Start menu.' }
        }
        elseif ($LASTEXITCODE -eq 4) { Write-Host 'Rocker is installed, but one part of it needs a look. It says which above.' }
        else { throw "Rocker wasn't installed. The lines above say why. Put that right, then paste the same line again." }
    } finally { Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue }
}
