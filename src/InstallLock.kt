import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

object InstallLock {
    private val localLocks = ConcurrentHashMap<String, ReentrantLock>()

    fun <T> withLock(root: Path, action: () -> T): T {
        val requested = root.toAbsolutePath().normalize()
        Files.createDirectories(requested)
        val directory = requested.toRealPath()
        val value = directory.toString()
        val key = if (System.getProperty("os.name").startsWith("Windows", true)) value.lowercase(Locale.ROOT) else value
        return localLocks.computeIfAbsent(key) { ReentrantLock() }.withLock {
            val lockFile = directory.resolve(".collective-launcher.lock")
            FileChannel.open(lockFile, StandardOpenOption.CREATE, StandardOpenOption.WRITE).use { channel ->
                channel.lock().use { action() }
            }
        }
    }
}
