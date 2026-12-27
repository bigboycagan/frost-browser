; Frost'u Windows'a tarayici olarak tanitir (Ayarlar > Varsayilan uygulamalar listesinde gorunur).
; Kurulum "currentUser" oldugu icin her sey HKCU altina yazilir.
!define FROST_CLIENT "Software\Clients\StartMenuInternet\FrostBrowser"
!define FROST_EXE "$INSTDIR\FrostBrowser.exe"

; Bilgisayardaki web sayfalari: "Birlikte ac" listesinde ve varsayilan uygulamalarda Frost da gorunur
!macro FROST_FILE_TYPE EXT
  WriteRegStr HKCU "Software\Classes\${EXT}\OpenWithProgids" "FrostHTML" ""
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities\FileAssociations" "${EXT}" "FrostHTML"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\FrostURL" "" "Frost Browser URL"
  WriteRegStr HKCU "Software\Classes\FrostURL" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\FrostURL\DefaultIcon" "" "${FROST_EXE},0"
  WriteRegStr HKCU "Software\Classes\FrostURL\shell\open\command" "" '"${FROST_EXE}" "%1"'

  WriteRegStr HKCU "${FROST_CLIENT}" "" "Frost Browser"
  WriteRegStr HKCU "${FROST_CLIENT}\DefaultIcon" "" "${FROST_EXE},0"
  WriteRegStr HKCU "${FROST_CLIENT}\shell\open\command" "" '"${FROST_EXE}"'
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities" "ApplicationName" "Frost Browser"
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities" "ApplicationDescription" "Hafif, sakin ve reklamsiz web tarayicisi"
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities" "ApplicationIcon" "${FROST_EXE},0"
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities\StartMenu" "StartMenuInternet" "FrostBrowser"
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities\URLAssociations" "http" "FrostURL"
  WriteRegStr HKCU "${FROST_CLIENT}\Capabilities\URLAssociations" "https" "FrostURL"

  WriteRegStr HKCU "Software\Classes\FrostHTML" "" "HTML"
  WriteRegStr HKCU "Software\Classes\FrostHTML\Application" "ApplicationName" "Frost Browser"
  WriteRegStr HKCU "Software\Classes\FrostHTML\DefaultIcon" "" "${FROST_EXE},0"
  WriteRegStr HKCU "Software\Classes\FrostHTML\shell\open\command" "" '"${FROST_EXE}" "%1"'
  !insertmacro FROST_FILE_TYPE ".html"
  !insertmacro FROST_FILE_TYPE ".htm"
  !insertmacro FROST_FILE_TYPE ".xhtml"
  !insertmacro FROST_FILE_TYPE ".shtml"

  WriteRegStr HKCU "Software\RegisteredApplications" "Frost Browser" "${FROST_CLIENT}\Capabilities"

  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegValue HKCU "Software\RegisteredApplications" "Frost Browser"
  DeleteRegKey HKCU "${FROST_CLIENT}"
  DeleteRegKey HKCU "Software\Classes\FrostURL"
  DeleteRegKey HKCU "Software\Classes\FrostHTML"
  DeleteRegValue HKCU "Software\Classes\.html\OpenWithProgids" "FrostHTML"
  DeleteRegValue HKCU "Software\Classes\.htm\OpenWithProgids" "FrostHTML"
  DeleteRegValue HKCU "Software\Classes\.xhtml\OpenWithProgids" "FrostHTML"
  DeleteRegValue HKCU "Software\Classes\.shtml\OpenWithProgids" "FrostHTML"
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend
