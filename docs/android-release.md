# 安卓打包与签名

## 本地打包（arm64）

```bash
scripts/package-android.sh             # 调试签名，可直接装到手机
scripts/package-android.sh --no-build  # 只改了打包逻辑时复用已有产物
scripts/package-android.sh --release   # release 编译 + 发布证书签名
```

需要 JDK 17、Android SDK（`platforms;android-36`、`build-tools;36.0.0`）与 NDK `27.3.13750724`。默认取 `~/.workbuddy/toolchains`，可用 `DIORAMA_ANDROID_TOOLS`（或逐项 `JAVA_HOME` / `ANDROID_HOME` / `NDK_HOME`）覆盖；已知坑写在 `scripts/lib/android-env.sh` 头部。产物在 `dist-android/`，发布包约 20 MB，调试包约 87 MB。

**从调试包切换到发布包前，先在手机上卸载调试包**：两者签名者不同，系统以 `INSTALL_FAILED_UPDATE_INCOMPATIBLE` 拒绝覆盖安装；卸载会清除本地数据。

## 发布证书

证书与口令不在仓库里，只在 `~/.diorama-signing/`（可用 `DIORAMA_SIGNING_DIR` 改位置）。`credentials.txt` 四个键：

| 键 | 含义 |
| --- | --- |
| `keystore` | `.jks` 的绝对路径 |
| `storePassword` | 密钥库口令 |
| `keyAlias` | 密钥别名（本仓库为 `diorama`） |
| `keyPassword` | 私钥口令 |

打包脚本据此生成 `gen/android/keystore.properties`（已被 `.gitignore` 排除）。缺凭据时 `--release` 直接失败，不产出「看着像发布包」的未签名包。

当前证书指纹（`keytool -list -v -keystore <jks> | grep SHA256` 可复核）：

```
AE:B2:80:9B:41:C3:EA:06:A4:0C:9F:62:6F:68:63:2F:41:0A:0B:7A:17:89:C0:88:FA:B7:29:B8:62:29:E0:5B
```

**证书只可备份，无法重新生成。** 应用身份由「包名 + 证书指纹」确定，证书丢失后用户只能卸载重装。`diorama-release.jks` 与 `credentials.txt` 需离线备份两份、放在不同介质上。

CI 使用的四个仓库 secret：

```
ANDROID_KEYSTORE_BASE64    base64 -w0 <jks>
ANDROID_STORE_PASSWORD     storePassword
ANDROID_KEY_ALIAS          keyAlias
ANDROID_KEY_PASSWORD       keyPassword
```
