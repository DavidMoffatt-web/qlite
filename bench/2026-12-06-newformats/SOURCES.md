# Sample files (not committed)

The 30 files this run previewed, one per type. They stay on the bench PC; only their names, sizes and origins are recorded here. Sizes are in bytes.

| File | Bytes | Where it came from |
|---|---:|---|
| arial.ttf | 1,045,720 | `C:\Windows\Fonts\arial.ttf` (byte-identical) |
| cambria.ttc | 1,792,664 | `C:\Windows\Fonts\cambria.ttc` (byte-identical) |
| MaterialIcons-Regular.otf | 1,645,184 | RustDesk install: `%LOCALAPPDATA%\rustdesk\data\flutter_assets\fonts\`. An icon font; no text .otf was found on the PC |
| citrix-font.woff | 40,084 | Citrix Workspace web assets: `C:\Program Files (x86)\Citrix\ICA Client\Receiver\WebModules\workspace\04c1d5b2….woff`, renamed |
| NVIDIASans-Regular.woff2 | 29,124 | NVIDIA app: `C:\Program Files\NVIDIA Corporation\NVIDIA app\www\assets\hashed\NVIDIASans_W_Rg.33fb51adcc625f4e.woff2`, renamed |
| article-image.avif | 23,035 | Chart image from a saved web article; same file as `bench/more-pictures` |
| photo.jxr | 505,328 | Encoded from the bench's photo-medium.jpg with WPF `WmpBitmapEncoder`; same file as `bench/more-pictures` |
| git-for-windows.ico | 89,745 | Git for Windows icon (23 sizes up to 256 px); same file as `bench/more-pictures` |
| diagram.svg | 1,364 | Hand-written SVG diagram with text labels; same file as `bench/more-pictures` |
| drawing.emf | 1,980 | Drawn with System.Drawing (shapes and text); same file as `bench/more-pictures` |
| flux.psd | 259,358 | Shipped with the Flux app: `%LOCALAPPDATA%\FluxSoftware\Flux\runtime\flux.psd` |
| skia-sample_1mp.dng | 87,116 | Public 1 MP DNG camera-RAW sample (file dated 2006); same file as `bench/more-pictures` |
| src.7z | 295,081 | Generated synthetic source tree (`tree/pkgNNN/subN/fileNNNNN.rs`) from the archive-listing bench |
| many.rar | 1,429,624 | Same kind of generated tree, RAR; from the archive-listing bench |
| src.tar | 55,644,160 | Same generated tree, uncompressed tar (21,601 entries) |
| src.tar.gz | 951,466 | Same tree, tar + gzip |
| src.tar.xz | 554,248 | Same tree, tar + xz |
| src.tar.bz2 | 671,857 | Same tree, tar + bzip2 |
| server.log.gz | 24,321 | Generated text log (about 9.5 MB unpacked), gzip; from the archive-listing bench |
| plugin.jar | 270 | Tiny generated zip with a JAR layout (manifest, one class, one resource) |
| demo.apk | 394 | Tiny generated zip with an APK layout (AndroidManifest.xml, classes.dex), renamed .apk. No real APK was on the PC |
| README | 53 | Two-line text file, no extension; from the archive-listing bench |
| blob.unknownext | 4,096 | 4 KB of binary data with an unknown extension; from the archive-listing bench |
| pwsh.exe | 301,384 | `C:\Program Files\PowerShell\7\pwsh.exe` (byte-identical, Authenticode-signed). Used because mspaint.exe isn't in System32 on this Windows 11 install |
| shell32.dll | 8,101,864 | `C:\Windows\System32\shell32.dll` (byte-identical) |
| installer.msi | 143,360 | Cached installer from `C:\Windows\Installer\` (Microsoft Visual C++ 2013 x64 Minimum Runtime 12.0.40664) |
| test.cer | 735 | Self-signed test certificate generated in memory with .NET, DER |
| test.pem | 1,049 | Same certificate, PEM |
| test.p7b | 782 | Same certificate as a PKCS#7 bundle |
| test.pfx | 2,406 | Same certificate with its key, PKCS#12 exported with an empty password. Nothing was added to the certificate store |
