# Unreleased

- **Telnet connections** on Windows, Linux and macOS. Save a host and port, then sign in from the terminal tab.
- **Telnet 連線**支援 Windows、Ubuntu 與 macOS。儲存主機與連接埠後，可在終端分頁登入。
- **Serial (COM) — Windows only.** Open a local COM port in a terminal tab with configurable baud rate, framing, flow control, and line endings. On Ubuntu and macOS, imported Serial profiles are retained and marked Windows only.
- **串列埠連線（僅限 Windows 版）**。可在終端分頁開啟本機 COM 埠並調整鮑率、資料格式、流量控制和換行。Ubuntu 與 macOS 會保留匯入的 Serial 連線並標示僅限 Windows。
- **Command button groups.** Give a button an optional group, then pick a group from the dropdown on the command bar to show only those buttons. Xshell `.qbl` imports are grouped under the file name.
- **命令按鈕群組**。按鈕可設定群組，再從命令列左側的下拉選單切換，只顯示該群組的按鈕。從 Xshell `.qbl` 匯入的按鈕會以檔名作為群組。
- **X11 forwarding for SSH.** Enable it on an SSH connection to run remote GUI apps such as `gedit` and see their windows locally. Needs a local X server (on Windows, e.g. VcXsrv) and `X11Forwarding yes` on the server; BOOKSHELL prints an install hint in the terminal when no X server is running.
- **SSH X11 轉送**。在 SSH 連線勾選後，可在遠端執行 `gedit` 等 GUI 程式並在本機顯示視窗。需要本機 X Server（Windows 可用 VcXsrv）以及伺服器端 `X11Forwarding yes`；偵測不到 X Server 時會在終端顯示安裝提示。
- **X11 GTK apps open locally.** With X11 forwarding on, BOOKSHELL sets `GDK_BACKEND=x11` in the remote shell after login, so GTK apps such as `meld` show up on your screen instead of on the remote machine's desktop (Wayland) session.
- **X11 下的 GTK 程式會顯示在本機**。開啟 X11 轉送時，BOOKSHELL 會在登入後於遠端 shell 設定 `GDK_BACKEND=x11`，讓 `meld` 等 GTK 程式顯示在本機，而不是開在遠端桌面（Wayland）上。
- **Side terminal fills the right column** when it is the only panel open there in the right-split layout.
- 右側分欄版面中只開 **Side Terminal** 時，終端會填滿整個右側欄。
- **Right-click copy on Linux pastes as plain text.** Right-clicking a terminal selection no longer puts the app's HTML on the X11 PRIMARY selection, so text synced through Barrier pastes correctly into apps such as Teams.
- Linux 上**右鍵複製會以純文字貼上**。在終端選取文字後按右鍵，不再把 app 的 HTML 放進 X11 PRIMARY，經由 Barrier 同步後貼到 Teams 等程式的文字會正確。
- **Two-line tabs.** In the left sidebar, choose *Tab rows → Two lines* in Settings → Appearance (or right-click the empty part of the tab list). Each tab gets a second line: the AI session name while an agent such as Claude Code runs in it, otherwise the marked cwd, otherwise the connection (`user@host`).
- **兩行分頁模式**。左側分頁欄可在「設定 → Appearance → Tab rows」選擇 *Two lines*（或在分頁清單空白處按右鍵切換）。每個分頁多一行：分頁中有 Claude Code 等 AI 工作階段時顯示 session 名稱，否則顯示標記的 cwd，再否則顯示連線（`user@host`）。
