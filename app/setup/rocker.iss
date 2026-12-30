; Rocker-Setup.exe: the same programs and the same installer as the ZIP, in one file to double-click. Made with Inno Setup 6.7.
;   ISCC /DVersion=0.5.0 /DFrom=<the unpacked x64 ZIP> /O<folder> app\setup\rocker.iss
; It installs nothing by itself. It unpacks to a temporary folder and runs app\install.ps1, which asks Windows once, adds Rocker
; to Installed apps, and takes care of updates and removal. So this has no uninstaller of its own.
; Without a person: Rocker-Setup.exe /VERYSILENT /SUPPRESSMSGBOXES. It ends with 0 when Rocker is installed, and with something
; else when it isn't. Run it as the person who'll use Rocker. Windows still asks, unless it's started as an administrator.
#ifndef Version
  #error Say which version with /DVersion=
#endif
#ifndef From
  #error Say where the unpacked ZIP is with /DFrom=
#endif

[Setup]
AppId=RockerSetup
AppName=Rocker
AppVersion={#Version}
AppVerName=Rocker {#Version}
AppPublisher=The Rocker authors
VersionInfoVersion={#Version}
VersionInfoDescription=Rocker Setup
OutputBaseFilename=Rocker-Setup
SetupIconFile=..\brand\icon.ico
WizardStyle=modern dynamic
WizardSmallImageFile=..\brand\icon-256.png
WizardImageFile=side.png
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
CreateAppDir=no
Uninstallable=no
CloseApplications=no
RestartApplications=no
Compression=lzma2/max
SolidCompression=yes

[Messages]
WizardReady=Install Rocker {#Version}
ReadyLabel1=Free and open source.
ReadyLabel2b=Click Install. Windows will ask if Windows PowerShell can make changes. Choose Yes. If you have Rocker already, this updates it and keeps your settings.
FinishedHeadingLabel=Rocker is installed
FinishedLabelNoIcons=Rocker is by the clock. Find Map, Library, Roadmap, and Calendar in Rocker or the Start menu. To remove it, use Installed apps in Windows Settings.

[Files]
Source: "{#From}\app\target\release\rocker.exe"; Flags: dontcopy
Source: "{#From}\app\target\release\rocker-cli.exe"; Flags: dontcopy
Source: "{#From}\app\target\release\rocker-dock.exe"; Flags: dontcopy
Source: "{#From}\app\target\release\Rocker Map.exe"; Flags: dontcopy
Source: "{#From}\app\install.ps1"; Flags: dontcopy
Source: "{#From}\app\brand\font\OFL.txt"; Flags: dontcopy
Source: "{#From}\LICENSE"; DestName: "LICENSE.txt"; Flags: dontcopy
Source: "{#From}\NOTICES.txt"; Flags: dontcopy

[Run]
Filename: "{commonpf64}\Rocker\Rocker.exe"; Description: "Open Rocker"; Flags: postinstall nowait skipifsilent

[Code]
var
  Working: TOutputProgressWizardPage;

procedure OpenText(Name: String);
var
  Code: Integer;
begin
  if not FileExists(ExpandConstant('{tmp}\') + Name) then ExtractTemporaryFile(Name);
  Exec(ExpandConstant('{sys}\notepad.exe'), AddQuotes(ExpandConstant('{tmp}\') + Name), '', SW_SHOWNORMAL, ewNoWait, Code);
end;

procedure OpenLicense(Sender: TObject; const Link: string; LinkType: TSysLinkType);
begin
  OpenText('LICENSE.txt');
end;

procedure OpenCredits(Sender: TObject; const Link: string; LinkType: TSysLinkType);
begin
  OpenText('NOTICES.txt');
end;

procedure AddLink(Words: String; Left: Integer; Click: TSysLinkEvent);
var
  Link: TNewLinkLabel;
begin
  Link := TNewLinkLabel.Create(WizardForm);
  Link.Parent := WizardForm.ReadyPage;
  Link.Caption := '<a>' + Words + '</a>';
  Link.Left := Left;
  Link.Top := WizardForm.ReadyLabel.Top + ScaleY(72);
  Link.OnLinkClick := Click;
end;

procedure InitializeWizard;
begin
  Working := CreateOutputProgressPage('Installing Rocker', 'Windows will ask if Windows PowerShell can make changes. Choose Yes.');
  Working.ProgressBar.Style := npbstMarquee;
  WizardForm.ReadyMemo.Visible := False;
  AddLink('License', WizardForm.ReadyLabel.Left, @OpenLicense);
  AddLink('Credits', WizardForm.ReadyLabel.Left + ScaleX(80), @OpenCredits);
end;

{ Puts one file where the installer looks for it. }
procedure Put(Name, Folder: String);
var
  Home: String;
begin
  Home := ExpandConstant('{tmp}\rocker\') + Folder;
  if not ForceDirectories(Home) then RaiseException('Could not make a temporary folder.');
  if FileExists(Home + '\' + Name) then exit;
  ExtractTemporaryFile(Name);
  if not RenameFile(ExpandConstant('{tmp}\') + Name, Home + '\' + Name) then RaiseException('Could not unpack ' + Name + '.');
end;

{ A path inside single quotes in PowerShell. }
function Quoted(Path: String): String;
begin
  StringChangeEx(Path, '''', '''''', True);
  Result := '''' + Path + '''';
end;

{ Runs the installer and gives back what it ended with, and what it said at the end. }
function Install(var Said: String): Integer;
var
  Shell, Words, Heard: String;
  Read: AnsiString;
begin
  Heard := ExpandConstant('{tmp}\said.txt');
  DeleteFile(Heard);
  Shell := ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe');
  { The installer writes its result straight to the console, so only a PowerShell around it can catch it. }
  Words := '-NoProfile -ExecutionPolicy Bypass -Command "$out = & ' + Quoted(Shell) + ' -NoProfile -ExecutionPolicy Bypass -File ' +
    Quoted(ExpandConstant('{tmp}\rocker\app\install.ps1')) + ' -NoBuild -Json 2>&1 | ForEach-Object { [string]$_ }; $code = $LASTEXITCODE; $last = @($out) -like ''{*'' | Select-Object -Last 1; ' +
    '$text = if ($last) { [string]($last | ConvertFrom-Json).message } else { (@($out) | Select-Object -Last 4) -join '' '' }; ' +
    '[IO.File]::WriteAllText(' + Quoted(Heard) + ', $text); exit $code"';
  if not Exec(Shell, Words, '', SW_HIDE, ewWaitUntilTerminated, Result) then
  begin
    Said := 'Windows PowerShell didn''t start: ' + SysErrorMessage(Result);
    Result := 1;
    exit;
  end;
  Said := '';
  if LoadStringFromFile(Heard, Read) then Said := UTF8Decode(Read);
  Log('The installer ended with ' + IntToStr(Result) + ': ' + Said);
end;

{ All of it happens here, because a failure here ends Setup with an error, silent or not. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
  Said: String;
begin
  Result := '';
  Working.SetText('If you can''t see the question, look for a flashing shield on the taskbar.', '');
  Working.Show;
  try
    try
      Put('rocker.exe', 'app\target\release');
      Put('rocker-cli.exe', 'app\target\release');
      Put('rocker-dock.exe', 'app\target\release');
      Put('Rocker Map.exe', 'app\target\release');
      Put('OFL.txt', 'app\brand\font');
      Put('install.ps1', 'app');
      repeat
        Code := Install(Said);
        if Said = '' then Said := 'The installer stopped with ' + IntToStr(Code) + '.';
        if Code = 3 then begin
          StringChangeEx(Said, 'then run this again', 'then choose Retry', True);
          StringChangeEx(Said, 'Run this again and', 'Choose Retry and', True);
        end;
      { 3 is something a person can put right: a window to close, or a No to Windows' question. }
      until (Code <> 3) or (SuppressibleMsgBox(Said, mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY);
      if Code = 4 then SuppressibleMsgBox('Rocker is installed, but one part didn''t go in.' + #13#10#13#10 + Said, mbInformation, MB_OK, IDOK)
      else if Code <> 0 then Result := Said;
    except
      Result := GetExceptionMessage;
    end;
  finally
    Working.Hide;
  end;
end;
