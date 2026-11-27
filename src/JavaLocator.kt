import java.io.File
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.util.concurrent.TimeUnit

object JavaLocator {
    private val windows=System.getProperty("os.name").startsWith("Windows",true)
    private val mac=System.getProperty("os.name").startsWith("Mac",true)
    private val executable=if(windows) "java.exe" else "java"
    private fun binary(home:Path)=home.resolve("bin").resolve(executable)
    private fun major(p:Path):Int? = runCatching {
        if(!Files.isRegularFile(p) || (!windows && !Files.isExecutable(p))) return null
        val proc=ProcessBuilder(p.toString(),"-version").redirectErrorStream(true).start()
        if(!proc.waitFor(5,TimeUnit.SECONDS)){proc.destroyForcibly();return null}
        val output=proc.inputStream.bufferedReader().readText()
        if(proc.exitValue()!=0) return null
        Regex("version \\\"(?:1\\.)?(\\d+)").find(output)?.groupValues?.get(1)?.toIntOrNull()
    }.getOrNull()
    fun custom(required:Int, path:String):Path {
        require(path.isNotBlank()) { "Выбери исполняемый файл Java в настройках." }
        val selected=Paths.get(path).toAbsolutePath().normalize()
        val version=major(selected) ?: error("Не удалось запустить выбранную Java: $selected")
        check(version>=required) { "Для этой версии Minecraft нужна Java $required или новее; выбрана Java $version." }
        return selected
    }
    fun find(required:Int, preferred:String=""):Path {
        val paths=linkedSetOf<Path>()
        fun add(path:Path?) { if(path!=null) paths.add(path.toAbsolutePath().normalize()) }
        val preferredPath=preferred.trim().takeIf { it.isNotEmpty() }?.let { Paths.get(it) }
        if(preferredPath!=null && (major(preferredPath) ?: 0)>=required) return preferredPath.toAbsolutePath().normalize()
        listOf("JAVA${required}_HOME","JAVA_HOME").forEach { env -> System.getenv(env)?.takeIf { it.isNotBlank() }?.let { add(binary(Paths.get(it))) } }
        add(binary(Paths.get(System.getProperty("java.home"))))
        System.getenv("PATH")?.split(File.pathSeparator)?.filter { it.isNotBlank() }?.forEach { add(Paths.get(it,executable)) }
        val home=Paths.get(System.getProperty("user.home"))
        val roots=mutableListOf(home.resolve(".jdks"),home.resolve(".sdkman/candidates/java"),home.resolve(".local/share/mise/installs/java"))
        if(mac) roots.addAll(listOf(Paths.get("/Library/Java/JavaVirtualMachines"),home.resolve("Library/Java/JavaVirtualMachines")))
        else if(windows) {
            listOf("ProgramFiles","ProgramFiles(x86)","LOCALAPPDATA").mapNotNull { System.getenv(it)?.let(Paths::get) }.forEach { base ->
                listOf("Java","Eclipse Adoptium","Microsoft","Zulu","Programs/Eclipse Adoptium","Programs/Microsoft","Programs/Java").forEach { roots.add(base.resolve(it)) }
            }
        } else roots.add(Paths.get("/usr/lib/jvm"))
        roots.forEach { dir -> if(Files.isDirectory(dir)) runCatching { Files.list(dir).use { stream -> stream.filter { Files.isDirectory(it) }.limit(100).forEach { candidate -> add(binary(candidate));if(mac)add(binary(candidate.resolve("Contents/Home"))) } } } }
        val found=paths.mapNotNull { path -> major(path)?.takeIf { it>=required }?.let { path to it } }.sortedBy { it.second }
        return found.firstOrNull()?.first ?: error("Java $required или новее не найдена. Установи JDK и укажи путь к ${executable} в настройках.")
    }
}
