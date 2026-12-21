package com.diorama.app

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.system.Os
import android.util.Log
import android.webkit.JavascriptInterface
import android.graphics.Bitmap
import android.os.Process
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.core.content.ContextCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File

/**
 * 主界面。只做三件 Tauri 模板没有替我们做的事，别的一概不碰。
 *
 * # 1. 把系统栏的真实高度交给网页
 *
 * `enableEdgeToEdge()` 让界面画到状态栏和手势条底下，而安卓的 WebView
 * **不认** `env(safe-area-inset-*)`（那是 iOS Safari 的机制），量出来恒为 0。
 * 于是所有靠 `env()` 留白的地方都等于没留：标题栏被状态栏压住、左侧栏顶部的
 * 「世界设定」点不到、底部入口被手势条盖住。
 *
 * 这里把 insets 量出来（像素除以 density 换成 CSS px）交给网页，网页写进
 * `--safe-top` / `--safe-bottom`，CSS 用 `var()` 读。**两处都给**：
 * - 网页启动时主动 `DioramaHost.insets()` 拉一次（不用赌加载时机）；
 * - 之后每次 inset 变化（转屏、折叠、手势条显隐）推一次 `__dioramaHostInsets`。
 *
 * 同一份数据里还带软键盘高度（`ime`）。edge-to-edge 之后系统不再替应用缩窗口，
 * 键盘是**盖**在界面上的：停在屏幕底部的输入区会被压住。网页拿它落成
 * `--ime-bottom`，键盘弹起时把底部让出来。
 *
 * # 2. 返回键先关浮层，再走「再按一次」
 *
 * Tauri 的 `TauriActivity` 把 `handleBackNavigation` 设成 false，也就是不注册
 * 返回回调 —— 结果是侧滑一下就 `finish()`，从抽屉里直接被弹回桌面。
 * 这里注册自己的回调：先问网页「还有浮层要关吗」，网页说关了就不再往下走；
 * 网页说没有，才提示一次，两秒内再按才退到后台。
 *
 * # 3. 选文件返回可读的真实路径
 *
 * `tauri-plugin-dialog` 在安卓上把系统返回的 `content://…` **原样**当作路径
 * 交出去（见插件的 `createPickFilesResult`）。Rust 侧 `std::fs` 打不开 URI，
 * 于是「选中了但读不出来」。这里改走 `ACTION_OPEN_DOCUMENT`，把选中的文件
 * 复制进应用自己的缓存目录，再把真实路径交回网页。
 *
 * 走 SAF 的好处是**不需要任何存储权限**：URI 授权只覆盖用户亲手选的那一个
 * 文件，所以清单里没有、也不需要 `READ_EXTERNAL_STORAGE` 或
 * `MANAGE_EXTERNAL_STORAGE`。
 *
 * # 4. 点名配置根目录
 *
 * 安卓的应用进程里没有任何一个「家目录」变量（`HOME` / `XDG_*` /
 * `LOCALAPPDATA` / `USERPROFILE` 全缺），Rust 侧的路径模块据此判定「本机没有
 * 可用的根」，所有要落盘的命令一律失败。见 [`attachBaseContext`]。
 */
class MainActivity : TauriActivity() {
  private var webView: WebView? = null

  /** 系统栏 inset，单位 CSS px，已按 density 折算。 */
  @Volatile private var insetsJson = """{"top":0,"bottom":0,"left":0,"right":0}"""

  /** 上一次按返回的时间；用来区分「关浮层」和「真的要退」。 */
  private var lastBackAt = 0L

  /** 正在等结果的选文件请求；值是对应的 JS 回调 id。 */
  private var pendingPickId: String? = null

  /** 正在等结果的「另存为」请求：JS 回调 id 与要复制的源文件。 */
  private var pendingSaveId: String? = null
  private var pendingSaveSrc: String? = null

  /**
   * 「另存为」：用户在系统文件选择器里选位置与文件名，这里把已导出的文件复制过去。
   * 走 `ACTION_CREATE_DOCUMENT`，同样不需要任何存储权限。结果复用
   * `__dioramaPickDone`：成功时 path 为所选文件的显示名，取消时为 null。
   */
  private val saveLauncher =
    registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
      val id = pendingSaveId ?: return@registerForActivityResult
      val src = pendingSaveSrc
      pendingSaveId = null
      pendingSaveSrc = null
      val uri: Uri? = result.data?.data
      if (result.resultCode != RESULT_OK || uri == null || src == null) {
        resolvePick(id, null, null)
        return@registerForActivityResult
      }
      try {
        File(src).inputStream().use { input ->
          contentResolver.openOutputStream(uri, "w").use { output ->
            requireNotNull(output) { "无法写入所选位置" }
            input.copyTo(output)
          }
        }
        resolvePick(id, displayName(uri) ?: uri.toString(), null)
      } catch (e: Exception) {
        resolvePick(id, null, e.message ?: "保存文件失败")
      }
    }

  private val pickLauncher =
    registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
      val id = pendingPickId ?: return@registerForActivityResult
      pendingPickId = null
      val uri: Uri? = result.data?.data
      if (result.resultCode != RESULT_OK || uri == null) {
        resolvePick(id, null, null)
        return@registerForActivityResult
      }
      try {
        resolvePick(id, copyToCache(uri), null)
      } catch (e: Exception) {
        resolvePick(id, null, e.message ?: "读取文件失败")
      }
    }

  /**
   * 替 Rust 侧点名配置根目录。
   *
   * `dio_core::paths` 靠 `$DIORAMA_HOME` / `$XDG_CONFIG_HOME` / `$LOCALAPPDATA` /
   * `$USERPROFILE` 找根。安卓的应用进程里这四个**一个都没有** —— 于是它判定
   * 「本机没有任何可用的根」，任何要落盘的命令都失败。真机上的表现就是：
   * 角色管理整页只剩一句 `读取角色列表失败：cannot resolve Diorama's config
   * directory`，设置、角色、世界设定全都进不去。
   *
   * 应用的私有目录只有宿主知道（`/data/user/0/<包名>/files`），所以在最早能拿到
   * Context 的位置把它命名出来。用 `Os.setenv` 而不是往 `Bundle` 里塞：Rust 读的
   * 是进程的 `environ`，两者共享同一个地址空间。
   *
   * 选 `filesDir` 而不是 `cacheDir`：系统会在空间紧张时清缓存，用户的角色卡和
   * 记忆不能跟着被清掉。再套一层 `diorama/` 是因为这个根要平铺 `keys.toml`、
   * `env.conf`、数据库和 `cards/`（见 `paths.rs` 的「一个平根命名三类目录」），
   * 不该和应用自己的其他文件混在一个目录里。
   */
  override fun attachBaseContext(newBase: Context) {
    try {
      val root = File(newBase.filesDir, "diorama").apply { mkdirs() }
      Os.setenv("DIORAMA_HOME", root.absolutePath, true)
    } catch (e: Exception) {
      // 设不上就退化成原来的报错，不该在启动路径上崩掉整个应用。
      Log.e("Diorama", "无法设置 DIORAMA_HOME：${e.message}")
    }
    super.attachBaseContext(newBase)
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    exportBundledOnnxRuntime()
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    // 返回键**必须**用回调而不是覆写 `onBackPressed()`：安卓 13 起系统走
    // `OnBackInvokedDispatcher`，没有注册回调时直接 finish，压根不会调
    // `onBackPressed`。用回调两条路径都能收到。
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() = onBackRequested()
    })
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
    webView.addJavascriptInterface(Bridge(), "DioramaHost")
    // WebView 自己的默认底色是白的，和窗口底一样要改成界面色（见 colors.xml）。
    webView.setBackgroundColor(ContextCompat.getColor(this, R.color.app_background))
    // wry 的 WebViewClient 是在这之后才装上的，等一帧再包。
    webView.post { guardRenderProcess(webView) }

    // 只**读**不消费：回调里原样返回 insets，界面仍然是全屏，留白交给网页。
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      // 软键盘高度。edge-to-edge 下系统不替我们缩窗口，键盘直接盖在界面上，
      // 输入框会被压住；网页拿这个值把停在底部的输入区往上让。
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      val d = view.resources.displayMetrics.density
      insetsJson = """{"top":${bars.top / d},"bottom":${bars.bottom / d},""" +
        """"left":${bars.left / d},"right":${bars.right / d},"ime":${ime / d}}"""
      pushInsets()
      insets
    }
    webView.post { ViewCompat.requestApplyInsets(webView) }
  }

  /**
   * 渲染进程兜底。
   *
   * 内存紧时系统可能单独杀掉 WebView 的渲染进程。wry 的 RustWebViewClient
   * 没处理 `onRenderProcessGone`，默认返回 false，系统就把整个应用一起杀掉
   * （用户看到的是闪退）。死掉的 WebView 不能复用，Tauri 也没有重建它的入口，
   * 所以这里改成：干净地重启一次应用。后台队列落在 SQLite 里，重启后接着跑；
   * 只有正在生成的那一句会丢 —— 和闪退一样，但不会弹崩溃，并直接回到应用。
   *
   * 做法是包一层：原 client 的五个方法原样转交（资源拦截、导航、页面事件
   * 都还是 wry 在管），只多接 `onRenderProcessGone` 这一个。
   */
  private fun guardRenderProcess(webView: WebView) {
    if (!WebViewFeature.isFeatureSupported(WebViewFeature.GET_WEB_VIEW_CLIENT)) return
    val inner = WebViewCompat.getWebViewClient(webView)
    if (inner is RenderGuardClient) return
    webView.webViewClient = RenderGuardClient(inner) { relaunch() }
  }

  private fun relaunch() {
    Log.e("Diorama", "WebView 渲染进程已结束，重启应用")
    val intent = packageManager.getLaunchIntentForPackage(packageName)?.apply {
      addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
    }
    if (intent != null) startActivity(intent)
    finish()
    Process.killProcess(Process.myPid())
  }

  private class RenderGuardClient(
    private val inner: WebViewClient,
    private val onGone: () -> Unit,
  ) : WebViewClient() {
    override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
      inner.shouldInterceptRequest(view, request)

    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
      inner.shouldOverrideUrlLoading(view, request)

    override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) =
      inner.onPageStarted(view, url, favicon)

    override fun onPageFinished(view: WebView, url: String) = inner.onPageFinished(view, url)

    override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) =
      inner.onReceivedError(view, request, error)

    override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
      onGone()
      return true
    }
  }

  /**
   * 告诉 Rust 侧 ONNX Runtime 在哪。
   *
   * 运行时随 APK 发行（Gradle 依赖 onnxruntime-android，useLegacyPackaging 让它
   * 安装时解压到 nativeLibraryDir）。ort 用 load-dynamic 按 `DIORAMA_ONNXRUNTIME_DYLIB`
   * 给的路径加载，所以必须在 `super.onCreate`（Rust 的 run() 在里面启动）之前写好。
   * 文件不在就不写，语义召回如实显示运行时未安装，仍走词法召回。
   */
  private fun exportBundledOnnxRuntime() {
    try {
      val lib = File(applicationInfo.nativeLibraryDir, "libonnxruntime.so")
      if (lib.isFile) Os.setenv("DIORAMA_ONNXRUNTIME_DYLIB", lib.absolutePath, true)
    } catch (e: Exception) {
      Log.w("Diorama", "ONNX Runtime 路径未能写入环境变量", e)
    }
  }

  /** 把当前 inset 推给网页。网页还没加载完时 `__dioramaHostInsets` 不存在，推了也无害。 */
  private fun pushInsets() {
    val w = webView ?: return
    val payload = insetsJson
    w.post {
      w.evaluateJavascript(
        "window.__dioramaHostInsets&&window.__dioramaHostInsets($payload)", null
      )
    }
  }

  /**
   * 一次返回动作。判定顺序是「网页的浮层 → 没有浮层则提示一次 → 再按才退」。
   *
   * 退用 `moveTaskToBack` 而不是 `finish`：`finish` 会把 Activity 连同 Rust 侧
   * 一起收掉，正在跑的那一局就没了。退到后台只是让位给桌面，回来接着用。
   */
  private fun onBackRequested() {
    val w = webView
    if (w == null) {
      moveTaskToBack(true)
      return
    }
    w.evaluateJavascript("(window.__dioramaBack?window.__dioramaBack():false)") { raw ->
      if (raw == "true") return@evaluateJavascript
      val now = System.currentTimeMillis()
      if (now - lastBackAt < 2000L) {
        lastBackAt = 0L
        moveTaskToBack(true)
      } else {
        lastBackAt = now
        w.evaluateJavascript(
          "window.__dioramaHostEvent&&window.__dioramaHostEvent('back-hint')", null
        )
      }
    }
  }

  /** 把选中的 URI 复制进缓存，返回真实路径。Rust 侧只能读真实路径。 */
  private fun copyToCache(uri: Uri): String {
    val name = displayName(uri) ?: "imported.char"
    val dir = File(cacheDir, "imports").apply { mkdirs() }
    val target = File(dir, name)
    contentResolver.openInputStream(uri).use { input ->
      requireNotNull(input) { "无法打开所选文件" }
      target.outputStream().use { output -> input.copyTo(output) }
    }
    return target.absolutePath
  }

  private fun displayName(uri: Uri): String? {
    contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
      if (c.moveToFirst() && !c.isNull(0)) return c.getString(0)
    }
    return uri.lastPathSegment?.substringAfterLast('/')
  }

  /**
   * 结果回给网页。路径可能含引号、反斜杠、中文 —— 必须转义后再拼进 JS 字面量，
   * 否则一个带引号的文件名就能把整个调用打断。
   */
  private fun resolvePick(id: String, path: String?, error: String?) {
    val w = webView ?: return
    val args =
      "${jsString(id)},${path?.let(::jsString) ?: "null"},${error?.let(::jsString) ?: "null"}"
    w.post {
      w.evaluateJavascript("window.__dioramaPickDone&&window.__dioramaPickDone($args)", null)
    }
  }

  private fun jsString(s: String): String {
    val sb = StringBuilder(s.length + 2)
    sb.append('\'')
    for (ch in s) {
      when (ch) {
        '\\' -> sb.append("\\\\")
        '\'' -> sb.append("\\'")
        '\n' -> sb.append("\\n")
        '\r' -> sb.append("\\r")
        '\u2028' -> sb.append("\\u2028")
        '\u2029' -> sb.append("\\u2029")
        '<' -> sb.append("\\u003c")
        else -> sb.append(ch)
      }
    }
    sb.append('\'')
    return sb.toString()
  }

  /**
   * 暴露给网页的对象。
   *
   * 注意所有方法都在 **JavaBridge 线程**上被调用，碰 UI 或启动 Activity
   * 必须切回主线程 —— 直接在桥线程里 `launch` 会抛。
   */
  inner class Bridge {
    @JavascriptInterface
    fun insets(): String = insetsJson

    /** 语义召回模型装好后，进程级单例要重启才会重新加载。 */
    @JavascriptInterface
    fun relaunch() {
      runOnUiThread { this@MainActivity.relaunch() }
    }

    @JavascriptInterface
    fun saveFile(srcPath: String, suggestedName: String, mime: String, callbackId: String) {
      runOnUiThread {
        pendingSaveId = callbackId
        pendingSaveSrc = srcPath
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
          addCategory(Intent.CATEGORY_OPENABLE)
          type = if (mime.isBlank()) "application/octet-stream" else mime
          putExtra(Intent.EXTRA_TITLE, suggestedName)
        }
        try {
          saveLauncher.launch(intent)
        } catch (e: Exception) {
          pendingSaveId = null
          pendingSaveSrc = null
          resolvePick(callbackId, null, e.message ?: "无法打开保存位置选择器")
        }
      }
    }

    @JavascriptInterface
    fun pickFile(mime: String, callbackId: String) {
      runOnUiThread {
        pendingPickId = callbackId
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
          addCategory(Intent.CATEGORY_OPENABLE)
          type = if (mime.isBlank()) "*/*" else mime
        }
        try {
          pickLauncher.launch(intent)
        } catch (e: Exception) {
          pendingPickId = null
          resolvePick(callbackId, null, e.message ?: "无法打开文件选择器")
        }
      }
    }
  }
}
