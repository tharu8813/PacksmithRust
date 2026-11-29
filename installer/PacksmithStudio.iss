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
CloseApplications=yes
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
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, 'InstallDir', WizardDirValue);
end;
