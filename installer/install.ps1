& {
    $ErrorActionPreference = 'Stop'
    if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on macOS or Linux.' }
    $machine = $env:PROCESSOR_ARCHITEW6432
    if (!$machine) { $machine = $env:PROCESSOR_ARCHITECTURE }
    $arch = switch ($machine) {
        'AMD64' { 'x86_64' }
        'ARM64' { 'aarch64' }
        default { throw 'Supported architectures: x86_64 and ARM64.' }
    }
    $bin = $env:LETCODE_INSTALL_DIR
    if (!$bin) { $bin = Join-Path $env:LOCALAPPDATA 'letcode\bin' }
    if ($bin -notmatch '^(?:[A-Za-z]:[\\/]|\\\\)' -or $bin.Contains(';')) {
        throw 'LETCODE_INSTALL_DIR must be an absolute path without semicolons.'
    }
    $bin = [IO.Path]::GetFullPath($bin)
    $proxy = $env:LETCODE_GH_PROXY
    if ($proxy -and $proxy -notin 'auto', 'off') { throw 'Expected LETCODE_GH_PROXY=auto or off.' }
    $curl = (Get-Command curl.exe -CommandType Application | Select-Object -First 1).Source
    $options = @('-q', '-fSL', '--proto', '=https', '--connect-timeout', '4', '--max-redirs', '8')
    $releases = 'https://github.com/letr007/letcode/releases'
    $version = $env:LETCODE_VERSION
    if (!$version -or $version -eq 'latest') {
        $release = 'latest/download'
        $apiRelease = 'latest'
        $version = $null
    } elseif ($version -match '^v?([0-9]+\.[0-9]+\.[0-9]+)$') {
        $version = $Matches[1]
        $release = "download/v$version"
        $apiRelease = "tags/v$version"
    } else { throw 'Expected LETCODE_VERSION=x.y.z.' }

    Write-Host "==> Checking release for Windows $arch"
    $sums = & $curl @options -s --max-time 8 --max-filesize 65536 "$releases/$release/SHA256SUMS"
    if ($LASTEXITCODE -ne 0) {
        Write-Host '    Trying release digests from api.github.com...'
        $json = & $curl @options -s --max-time 8 --max-filesize 1048576 "https://api.github.com/repos/letr007/letcode/releases/$apiRelease"
        if ($LASTEXITCODE -ne 0) { throw 'Cannot get a trusted checksum from GitHub.' }
        $sums = foreach ($asset in (ConvertFrom-Json -InputObject ($json -join "`n")).assets) {
            if ($asset.digest -match '^sha256:([0-9a-f]{64})$') { "$($Matches[1])  $($asset.name)" }
        }
    }
    $pattern = '^([0-9a-f]{64})\s+letcode-([0-9]+\.[0-9]+\.[0-9]+)-' + $arch + '-pc-windows-msvc\.zip$'
    $entries = @(foreach ($line in $sums) {
        if ($line -match $pattern -and (!$version -or $version -eq $Matches[2])) {
            [pscustomobject]@{ Hash = $Matches[1]; Version = $Matches[2] }
        }
    })
    if ($entries.Count -ne 1) { throw "No unique Windows checksum for $arch." }
    $version = $entries[0].Version
    $folder = "letcode-$version-$arch-pc-windows-msvc"
    $direct = "$releases/download/v$version/$folder.zip"

    function Measure-Routes($names) {
        $probes = foreach ($name in $names) {
            $url = if ($name -eq 'GitHub') { $direct } else { "https://$name/$direct" }
            $info = [Diagnostics.ProcessStartInfo]::new()
            $info.FileName = $curl
            $info.UseShellExecute = $false
            $info.CreateNoWindow = $true
            $info.RedirectStandardOutput = $true
            $info.Arguments = "-qfsL --proto =https --connect-timeout 4 --max-time 5 --range 0-524287 --max-filesize 524288 -o NUL -w `"%{http_code} %{speed_download}`" $url"
            [pscustomobject]@{ Name = $name; Url = $url; Process = [Diagnostics.Process]::Start($info) }
        }
        foreach ($probe in $probes) {
            $result = $probe.Process.StandardOutput.ReadToEnd()
            $probe.Process.WaitForExit()
            $probe.Process.Dispose()
            $speed = 0
            if ($result -match '^206 ([0-9]+)') { $speed = [math]::Floor([double]$Matches[1] / 1024) }
            Write-Host "    $($probe.Name): $speed KiB/s"
            [pscustomobject]@{ Name = $probe.Name; Url = $probe.Url; Speed = $speed }
        }
    }

    function Get-Archive($route) {
        Write-Host "==> Downloading letcode v$version from $($route.Name)"
        $progress = if ([Console]::IsErrorRedirected) { '--silent' } else { '--progress-bar' }
        & $curl @options $progress --max-time 300 --speed-limit 16384 --speed-time 15 --max-filesize 134217728 -o $archive $route.Url
        if ($LASTEXITCODE -ne 0) { return $false }
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $entries[0].Hash) {
            Write-Warning "SHA-256 mismatch from $($route.Name)."
            return $false
        }
        return $true
    }

    function Save-Archive {
        if ($proxy -eq 'off') {
            if (Get-Archive @{ Name = 'GitHub'; Url = $direct }) { return }
            throw 'Download failed.'
        }
        Write-Host '==> Checking download speed'
        $routes = @(Measure-Routes 'GitHub')
        if ($routes[0].Speed -ge 256) {
            if (Get-Archive $routes[0]) { return }
            $routes = @()
        }
        $routes += Measure-Routes @('gh-proxy.org', 'ghproxy.net')
        foreach ($route in ($routes | Sort-Object Speed -Descending)) {
            if (Get-Archive $route) { return }
        }
        throw 'Download failed on all routes.'
    }

    $tmp = Join-Path $bin ([IO.Path]::GetRandomFileName())
    $archive = Join-Path $tmp 'release.zip'
    $staged = Join-Path $tmp 'letcode.exe'
    $target = Join-Path $bin 'letcode.exe'
    [void][IO.Directory]::CreateDirectory($tmp)
    try {
        Save-Archive
        Write-Host '    SHA-256 verified'
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            $exe = $zip.GetEntry("$folder/letcode.exe")
            if (!$exe -or !$exe.Length) { throw 'Missing letcode.exe in the release archive.' }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($exe, $staged)
        } finally { $zip.Dispose() }
        if ([IO.File]::Exists($target)) {
            [IO.File]::Replace($staged, $target, (Join-Path $tmp 'previous.exe'))
        } else {
            [IO.File]::Move($staged, $target)
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force
    }
    Write-Host "==> Installed letcode v$version to $target"
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($userPath -split ';') -notcontains $bin) {
        $newPath = if ($userPath) { "$bin;$userPath" } else { $bin }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "==> Added $bin to user PATH"
    }
    if (($env:Path -split ';') -notcontains $bin) { $env:Path = "$bin;$env:Path" }
    Write-Host '    Run letcode to get started.'
}
