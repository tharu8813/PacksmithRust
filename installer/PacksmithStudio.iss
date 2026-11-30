; Packsmith Studio unsigned preview installer, Inno Setup 6.3+.
; Build only from the verified portable package, using build_installer.ps1.
#ifndef AppVersion
  #error AppVersion is required
#endif
#ifndef PayloadDir
  #error PayloadDir is required
#endif
#ifndef OutputDir
  #error OutputDir is required
#endif
[Setup]
AppId={{B047B07F-1F34-4B89-AFF0-1F0C3D9E2D60}
AppName=Packsmith Studio
AppVersion={#AppVersion}
AppPublisher=Packsmith Studio
DefaultDirName={localappdata}\Programs\Packsmith Studio
DefaultGroupName=Packsmith Studio
DisableProgramGroupPage=yes
DisableDirPage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename=PacksmithStudio-{#AppVersion}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\PacksmithStudio.exe
CloseApplications=no
RestartApplications=no
AllowNoIcons=yes
UsePreviousAppDir=yes
[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
[Icons]
Name: "{autoprograms}\Packsmith Studio"; Filename: "{app}\PacksmithStudio.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\Packsmith Studio"; Filename: "{app}\PacksmithStudio.exe"; WorkingDir: "{app}"; Tasks: desktopicon
[Run]
Filename: "{app}\PacksmithStudio.exe"; Description: "Launch Packsmith Studio"; Flags: nowait postinstall skipifsilent unchecked
[Code]
function GetFileAttributesW(lpFileName: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall';

{ Inno Setup 6.x is a 32-bit process. OPEN_EXISTING never creates/truncates
  a file. Write/delete-access probes refuse locked managed payload files. }
function OpenExistingForWrite(lpFileName: String; dwDesiredAccess, dwShareMode,
  lpSecurityAttributes, dwCreationDisposition, dwFlagsAndAttributes, hTemplateFile: LongWord): LongWord;
  external 'CreateFileW@kernel32.dll stdcall';
function CloseFileHandle(Handle: LongWord): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function HasReparseAncestor(Path: String): Boolean;
var
  Attr: LongWord;
  Parent: String;
begin
  Result := False;
  while Path <> '' do begin
    Attr := GetFileAttributesW(Path);
    if (Attr <> $FFFFFFFF) and ((Attr and $400) <> 0) then begin
      Result := True;
      Exit;
    end;
    Parent := ExtractFileDir(Path);
    if CompareText(Parent, Path) = 0 then Break;
    Path := Parent;
  end;
end;

{ Probe only managed paths, not arbitrary user-owned files. Missing files
  are allowed for repair. Handles are released immediately: this is a
  preflight, not a transaction or guarantee against a later lock. }
function CheckInstalledFile(Name: String): String;
var
  Handle, Attr: LongWord;
begin
  Result := '';
  if HasReparseAncestor(Name) then begin
    Result := 'Linked installation payload path: ' + Name;
    Exit;
  end;
  Attr := GetFileAttributesW(Name);
  if Attr = $FFFFFFFF then Exit;
  if (Attr and $10) <> 0 then begin
    Result := 'A directory occupies an installation file path: ' + Name;
    Exit;
  end;
  { GENERIC_WRITE or DELETE; share read, write and delete; OPEN_EXISTING. }
  Handle := OpenExistingForWrite(Name, $40010000, 7, 0, 3, $80, 0);
  if Handle = $FFFFFFFF then begin
    Result := 'Close Packsmith Studio and any program locking this installation file, then retry: ' + Name;
    Exit;
  end;
  CloseFileHandle(Handle);
end;

function IsManagedNoticeName(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  if Length(Name) <> 12 then Exit;
  if (Name[5] <> '-') or (CompareText(Copy(Name, 9, 4), '.txt') <> 0) then Exit;
  for I := 1 to 8 do
    if (I <> 5) and ((Name[I] < '0') or (Name[I] > '9')) then Exit;
  Result := True;
end;

function CheckPayloadWritable(Dir: String): String;
var
  Prefix, NoticeDir: String;
  Attr: LongWord;
  FindRec: TFindRec;
begin
  Prefix := AddBackslash(Dir);
  Result := CheckInstalledFile(Prefix + 'PacksmithStudio.exe');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'manifest.json');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'README.txt');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'Cargo.lock');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'dependency-inventory.json');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'third-party-index.json');
  if Result <> '' then Exit;
  Result := CheckInstalledFile(Prefix + 'THIRD-PARTY-NOTICES.txt');
  if Result <> '' then Exit;

  NoticeDir := Prefix + 'third-party';
  if HasReparseAncestor(NoticeDir) then begin
    Result := 'Linked installation notice directory: ' + NoticeDir;
    Exit;
  end;
  Attr := GetFileAttributesW(NoticeDir);
  if Attr = $FFFFFFFF then Exit;
  if (Attr and $10) = 0 then begin
    Result := 'A file occupies the installation notice directory: ' + NoticeDir;
    Exit;
  end;
  { Include existing canonical notice paths, even if a newer package
    does not contain that particular notice. Unrelated names are ignored. }
  if FindFirst(AddBackslash(NoticeDir) + '*', FindRec) then begin
    try
      repeat
        if IsManagedNoticeName(FindRec.Name) then begin
          Result := CheckInstalledFile(AddBackslash(NoticeDir) + FindRec.Name);
          if Result <> '' then Exit;
        end;
      until not FindNext(FindRec);
    finally
      FindClose(FindRec);
    end;
  end;
end;

function IsEmptyDirectory(Dir: String): Boolean;
var
  FindRec: TFindRec;
begin
  Result := False;
  if FindFirst(AddBackslash(Dir) + '*', FindRec) then begin
    Result := True;
    try
      repeat
        if (FindRec.Name <> '.') and (FindRec.Name <> '..') then begin
          Result := False;
          Exit;
        end;
      until not FindNext(FindRec);
    finally
      FindClose(FindRec);
    end;
  end;
end;

{ Strict numeric version, three components or PE's four with zero revision.
  Compare without lexical ordering or integer overflow. }
function ParseStableVersion(Value: String; var Number: Int64): Boolean;
var
  Part: String;
  P, I, J, N: Integer;
begin
  Result := False;
  Number := 0;
  for I := 1 to 4 do begin
    P := Pos('.', Value);
    if P > 0 then begin
      Part := Copy(Value, 1, P - 1);
      Delete(Value, 1, P);
    end else begin
      Part := Value;
      Value := '';
    end;
    if (Length(Part) = 0) or (Length(Part) > 5) then Exit;
    for J := 1 to Length(Part) do
      if (Part[J] < '0') or (Part[J] > '9') then Exit;
    N := StrToIntDef(Part, -1);
    if (N < 0) or (N > 65535) then Exit;
    if I = 4 then begin
      Result := (N = 0) and (P = 0);
      Exit;
    end;
    Number := Number * 65536 + N;
    if P = 0 then begin
      Result := I = 3;
      Exit;
    end;
  end;
end;

function ValidateInstalledVersion(Dir: String): String;
var
  Installed, BinaryVersion: String;
  Incoming, Existing: Int64;
begin
  Result := '';
  if not ParseStableVersion('{#AppVersion}', Incoming) then begin
    Result := 'Unsupported installer version.';
    Exit;
  end;
  if not RegQueryStringValue(HKCU64,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{B047B07F-1F34-4B89-AFF0-1F0C3D9E2D60}_is1',
    'DisplayVersion', Installed) then begin
    Result := 'Cannot determine the registered installed version. Remove the previous installation first.';
    Exit;
  end;
  if not ParseStableVersion(Installed, Existing) then begin
    Result := 'Unrecognized installed version. Remove the previous installation first.';
    Exit;
  end;
  if Existing > Incoming then begin
    Result := 'Downgrade blocked: a newer version is already registered.';
    Exit;
  end;
  if FileExists(AddBackslash(Dir) + 'PacksmithStudio.exe') then begin
    if not GetVersionNumbersString(AddBackslash(Dir) + 'PacksmithStudio.exe', BinaryVersion) then begin
      Result := 'Cannot read installed executable version. Remove the previous installation first.';
      Exit;
    end;
    if not ParseStableVersion(BinaryVersion, Existing) then begin
      Result := 'Unrecognized installed executable version. Remove the previous installation first.';
      Exit;
    end;
    if Existing > Incoming then Result := 'Downgrade blocked: a newer executable is installed.';
  end;
end;

function ValidateDestination: String;
var
  Dir, DataDir, Previous, Raw: String;
begin
  Result := '';
  Raw := WizardDirValue;
  Dir := RemoveBackslash(ExpandFileName(Raw));
  if (Length(Dir) <= 3) or (Copy(Dir, 2, 2) <> ':\') then begin
    Result := 'Choose a dedicated folder on a local drive, not a drive root or network path.';
    Exit;
  end;
  DataDir := AddBackslash(ExpandFileName(ExpandConstant('{localappdata}\PacksmithStudioRust')));
  if (Pos(Lowercase(DataDir), Lowercase(AddBackslash(Dir))) = 1) or
     (Pos(Lowercase(AddBackslash(Dir)), Lowercase(DataDir)) = 1) then begin
    Result := 'Choose a folder separate from Packsmith user data and its parent folders.';
    Exit;
  end;
  if HasReparseAncestor(Dir) then begin
    Result := 'Linked or redirected installation folders are not supported.';
    Exit;
  end;
  if FileExists(Dir) then begin
    Result := 'A file already occupies the installation folder.';
    Exit;
  end;
  Previous := GetPreviousData('InstallDir', '');
  if Previous <> '' then begin
    if CompareText(Dir, RemoveBackslash(ExpandFileName(Previous))) <> 0 then begin
      Result := 'Uninstall the previous installation before choosing a different folder.';
      Exit;
    end;
    Result := ValidateInstalledVersion(Dir);
  end else if DirExists(Dir) and not IsEmptyDirectory(Dir) then begin
    Result := 'Choose a new or empty installation folder. Existing unrelated files are not overwritten.';
    Exit;
  end;
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  ErrorText: String;
begin
  Result := True;
  if (CurPageID = wpSelectDir) and not WizardSilent then begin
    ErrorText := ValidateDestination;
    if ErrorText <> '' then begin
      MsgBox(ErrorText, mbError, MB_OK);
      Result := False;
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := ValidateDestination;
  if Result = '' then Result := CheckPayloadWritable(WizardDirValue);
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'InstallDir', WizardDirValue);
end;
