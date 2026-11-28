import java.io.File
import com.google.gson.*
import java.awt.*
import java.net.URI
import java.net.http.*
import java.nio.file.*
import java.nio.file.attribute.PosixFilePermissions
import java.security.MessageDigest
import java.util.UUID
import java.util.Locale
import java.util.zip.ZipFile
import javax.swing.*
import kotlin.concurrent.thread
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import java.time.Duration
import java.util.concurrent.TimeUnit

data class Target(val mc:String,val loader:String,val api:String,val baritone:String,val barHash:String,val java:Int)
val targets = listOf(
 Target("1.21.4","0.19.5","0.119.4+1.21.4","https://raw.githubusercontent.com/m1919810/SlimefunHelper/1.21.4/libs/baritone-meteor-1.21.4.jar","6b50dba3a709a795432a90940f2aed9f323de72d493595169f6fd3c6baf4ddf9",21),
 Target("1.21.11","0.19.5","0.141.6+1.21.11","https://raw.githubusercontent.com/m1919810/SlimefunHelper/1.21.11/libs/baritone-meteor-1.21.11.jar","3e8c7ab86b7c0148f8711ca2e7cb608712dbc2a97253de0f131ec3db41a2bd3c",21),
 Target("26.2","0.20.1","0.161.0+26.2","https://github.com/cabaletta/baritone/releases/download/v1.19.0/baritone-api-fabric-1.19.0.jar","eca6e2fdf43c6657fe9fea10a8f9a7572d78dc91ad389b998b808bd28fa5b5d1",25))
private val apiHashes=mapOf("1.21.4" to "d183bacb845167f09264c2f90322b7ecffe8826debda6f60e597889264bef4af", "1.21.11" to "bdff7fd7e220085cfad2ff9b1f40dde6534ae0b96cf378f97a374bc54cb9ed0f", "26.2" to "e5b858ceb13290c274e31cb888ff5a1a40cb91067e7ffab0b5b775aec51e216a")
private val http=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(20)).followRedirects(HttpClient.Redirect.NORMAL).build()
private fun JsonObject.str(k:String,default:String="")=get(k)?.takeUnless{it.isJsonNull}?.asString?:default
private fun JsonObject.obj(k:String)=getAsJsonObject(k)?:JsonObject()
private fun JsonObject.arr(k:String)=getAsJsonArray(k)?:JsonArray()
private fun json(url:String):JsonObject { val req=HttpRequest.newBuilder(URI(url)).header("User-Agent","CollectiveKotlinLauncher/1.0").timeout(Duration.ofSeconds(90)).build();val r=http.send(req,HttpResponse.BodyHandlers.ofString());check(r.statusCode()==200){"HTTP ${r.statusCode()}: $url"};return JsonParser.parseString(r.body()).asJsonObject }
private fun hash(p:Path,algorithm:String):String {val d=MessageDigest.getInstance(algorithm);Files.newInputStream(p).use { val b=ByteArray(65536);while(true){val n=it.read(b);if(n<0) break; d.update(b,0,n)} };return d.digest().joinToString(""){"%02x".format(it)}}
fun fetch(url:String,dest:Path,sha1:String="",sha256:String="") { if(Files.isRegularFile(dest) && (sha1.isNotEmpty() || sha256.isNotEmpty()) && (sha1.isEmpty() || hash(dest,"SHA-1")==sha1) && (sha256.isEmpty() || hash(dest,"SHA-256")==sha256)) return
 Files.createDirectories(dest.parent); val temp=Files.createTempFile(dest.parent,"download-",".part");try{val req=HttpRequest.newBuilder(URI(url)).header("User-Agent","CollectiveKotlinLauncher/1.0").timeout(Duration.ofSeconds(90)).build();val r=http.send(req,HttpResponse.BodyHandlers.ofFile(temp));check(r.statusCode()==200){"HTTP ${r.statusCode()}: $url"};if(sha1.isNotEmpty())check(hash(temp,"SHA-1")==sha1){"SHA-1 не совпал: $url"};if(sha256.isNotEmpty())check(hash(temp,"SHA-256")==sha256){"SHA-256 не совпал: $url"};Files.move(temp,dest,StandardCopyOption.REPLACE_EXISTING)}finally{Files.deleteIfExists(temp)}}
private fun mavenPath(name:String):String {val a=name.split(':');require(a.size>=3);val group=a[0].replace('.','/');val classifier=if(a.size>3) "-${a[3]}" else "";return "$group/${a[1]}/${a[2]}/${a[1]}-${a[2]}$classifier.jar"}
private val os=when {System.getProperty("os.name").startsWith("Windows",true)->"windows";System.getProperty("os.name").startsWith("Mac",true)->"osx";else->"linux"}
private fun args(array:JsonArray):List<String> {val out= mutableListOf<String>();for(e in array){if(e.isJsonPrimitive)out+=e.asString else {val x=e.asJsonObject;if(!allowed(x))continue;val v=x.get("value");if(v.isJsonArray)v.asJsonArray.forEach{out+=it.asString}else out+=v.asString}};return out}
private fun safePath(root:Path,name:String):Path {val p=root.resolve(name).normalize();require(p.startsWith(root.normalize())){"Небезопасный путь: $name"};return p}
private fun artifact(o:JsonObject,libs:Path):Path? {if(!allowed(o))return null;val art=o.obj("downloads").obj("artifact");val name=o.str("name");val path=art.str("path",mavenPath(name));val url=art.str("url",o.str("url")+path);check(url.startsWith("https://")){"Нет HTTPS-адреса библиотеки: $name"};val dest=safePath(libs,path);fetch(url,dest,art.str("sha1",o.str("sha1")));return dest}
private fun copyClient(src:Path,dest:Path,mc:String){require(Files.isRegularFile(src)){"Нет файла клиента: $src"};ZipFile(src.toFile()).use {z-> val ent=z.getEntry("fabric.mod.json")?:error("В JAR нет fabric.mod.json");val m=JsonParser.parseString(z.getInputStream(ent).reader().readText()).asJsonObject;check(m.str("id")=="collective"){"Выбран не Collective Client"};val dep=m.obj("depends").str("minecraft");check(dep==mc||dep==">=$mc"){"JAR для Minecraft $dep, требуется $mc"}};Files.copy(src,dest,StandardCopyOption.REPLACE_EXISTING)}
private fun fabricModId(path:Path):String? = runCatching {
 ZipFile(path.toFile()).use { zip ->
  val entry=zip.getEntry("fabric.mod.json") ?: return@use null
  JsonParser.parseString(zip.getInputStream(entry).bufferedReader().use { it.readText() }).asJsonObject.str("id").lowercase(Locale.ROOT)
 }
}.getOrNull()
private fun javaMajor(path:String):Int {val p=ProcessBuilder(path,"-version").redirectErrorStream(true).start();val s=p.inputStream.bufferedReader().readText();check(p.waitFor()==0){"Java не запускается: $path"};val ver=Regex("version \\\"(?:1\\.)?(\\d+)").find(s)?.groupValues?.get(1)?.toIntOrNull();return ver?:error("Не удалось определить версию Java: $s")}
private fun versionParts(value:String)=Regex("\\d+").findAll(value).mapNotNull { it.value.toIntOrNull() }.toList()
private fun compareVersions(left:String,right:String):Int {
 val a=versionParts(left);val b=versionParts(right)
 for(i in 0 until maxOf(a.size,b.size)){val cmp=(a.getOrElse(i){0}).compareTo(b.getOrElse(i){0});if(cmp!=0)return cmp}
 return 0
}
private fun allowed(o:JsonObject, systemVersion:String=System.getProperty("os.version"), systemOs:String=os):Boolean {
 if(!o.has("rules"))return true
 var yes=false
 for(e in o.arr("rules")) {
  val r=e.asJsonObject;val so=r.obj("os");val name=so.str("name");val arch=so.str("arch");val features=r.obj("features")
  if(name.isNotEmpty()&&name!=systemOs)continue
  if(arch.isNotEmpty()&&!Regex(arch).containsMatchIn(System.getProperty("os.arch")))continue
  if(so.has("version")&&!Regex(so.str("version")).containsMatchIn(systemVersion))continue
  val range=so.obj("versionRange")
  if(range.has("min")&&compareVersions(systemVersion,range.str("min"))<0)continue
  if(range.has("max")&&compareVersions(systemVersion,range.str("max"))>0)continue
  if(features.entrySet().any { it.value.asBoolean })continue
  yes=r.str("action")=="allow"
 }
 return yes
}
fun run(target:Target,root:Path,user:String,java:String,client:Path,session:MicrosoftSession?=null,log:(String)->Unit,onGameStarted:()->Unit={}) {
 InstallLock.withLock(root) { runLocked(target,root,user,java,client,session,log,onGameStarted) }
}
private fun runLocked(target:Target,root:Path,user:String,java:String,client:Path,session:MicrosoftSession?,log:(String)->Unit,onGameStarted:()->Unit) {
  require(Regex("[A-Za-z0-9_]{3,16}").matches(user)){"Имя игрока: 3–16 латинских букв, цифр или _"};val major=javaMajor(java);check(major>=target.java){"Нужна Java ${target.java} или новее, найдена $major"};val game=root.resolve(target.mc);val libs=root.resolve("libraries");val assets=root.resolve("assets");val mods=game.resolve("mods");Files.createDirectories(mods)
  Files.list(game).use { stream -> stream.filter { Files.isRegularFile(it) && it.fileName.toString().startsWith("launch-") && it.fileName.toString().endsWith(".args") }.forEach { Files.deleteIfExists(it) } }
  val modJars=Files.list(mods).use { stream -> stream.filter { Files.isRegularFile(it) && it.fileName.toString().endsWith(".jar",true) }.toList() }
  modJars.forEach { jar ->
   val filename=jar.fileName.toString()
   val managedId=ManagedMods.files[filename.lowercase(Locale.ROOT)]
   val id=fabricModId(jar)
   if(managedId!=null) check(filename==filename.lowercase(Locale.ROOT) && id==managedId) { "${jar.fileName} конфликтует со встроенным модом $managedId; перемести файл вручную" }
   else check(id==null || id !in ManagedMods.ids) { "${jar.fileName} дублирует встроенный мод $id; удали этот JAR вручную" }
  }
 log("Получение метаданных Minecraft ${target.mc}");val manifest=json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json");val item=manifest.arr("versions").map{it.asJsonObject}.firstOrNull{it.str("id")==target.mc}?:error("Версия Minecraft не найдена");val version=json(item.str("url"));val profile=json("https://meta.fabricmc.net/v2/versions/loader/${target.mc}/${target.loader}/profile/json")
 val gameJar=root.resolve("versions/${target.mc}/${target.mc}.jar");val dl=version.obj("downloads").obj("client");fetch(dl.str("url"),gameJar,dl.str("sha1"));log("Загрузка библиотек")
  val cp=linkedMapOf<String,Path>();for(e in (version.arr("libraries").toList()+profile.arr("libraries").toList())){val lib=e.asJsonObject;artifact(lib,libs)?.let{val parts=lib.str("name").split(':');val key=parts[0]+":"+parts[1]+":"+parts.drop(3).joinToString(":");cp[key]=it}};cp["minecraft-client"]=gameJar
 val natives=game.resolve("natives");Files.createDirectories(natives);for(e in version.arr("libraries")){val lib=e.asJsonObject;if(!allowed(lib))continue;val cl=lib.obj("natives").str(os).replace("\u0024{arch}",if(System.getProperty("os.arch").contains("64"))"64" else "32");if(cl.isEmpty())continue;val d=lib.obj("downloads").obj("classifiers").obj(cl);if(!d.has("url"))continue;val jar=safePath(libs,d.str("path"));fetch(d.str("url"),jar,d.str("sha1"));ZipFile(jar.toFile()).use{z->z.entries().asSequence().filter{!it.isDirectory&&!it.name.startsWith("META-INF/")}.forEach{en->val out=safePath(natives,en.name);Files.createDirectories(out.parent);z.getInputStream(en).use{Files.copy(it,out,StandardCopyOption.REPLACE_EXISTING)}}}}
 val ai=version.obj("assetIndex");val aid=ai.str("id");val index=assets.resolve("indexes/$aid.json");fetch(ai.str("url"),index,ai.str("sha1"));val objects=JsonParser.parseString(Files.readString(index)).asJsonObject.obj("objects");val done=AtomicInteger();log("Загрузка ресурсов: ${objects.size()}");val pool=Executors.newFixedThreadPool(12);try{val jobs=objects.entrySet().map{entry->pool.submit {val h=entry.value.asJsonObject.str("hash");require(h.matches(Regex("[0-9a-f]{40}")));fetch("https://resources.download.minecraft.net/${h.take(2)}/$h",assets.resolve("objects/${h.take(2)}/$h"),h);val n=done.incrementAndGet();if(n%200==0)log("Ресурсы: $n/${objects.size()}")}};jobs.forEach{it.get()}}finally{pool.shutdownNow()}
 log("Установка Fabric API и Baritone");val apienc=target.api.replace("+","%2B");fetch("https://maven.fabricmc.net/net/fabricmc/fabric-api/fabric-api/$apienc/fabric-api-$apienc.jar",mods.resolve("fabric-api.jar"),sha256=apiHashes.getValue(target.mc));fetch(target.baritone,mods.resolve("baritone.jar"),sha256=target.barHash);copyClient(client,mods.resolve("collective.jar"),target.mc)
 val uuid=session?.uuid ?: UUID.nameUUIDFromBytes("OfflinePlayer:$user".toByteArray(Charsets.UTF_8)).toString().replace("-","");val replacements=mapOf("auth_player_name" to (session?.playerName ?: user),"version_name" to "fabric-loader-${target.loader}-${target.mc}","game_directory" to game.toAbsolutePath().toString(),"assets_root" to assets.toAbsolutePath().toString(),"assets_index_name" to aid,"auth_uuid" to uuid,"auth_access_token" to (session?.accessToken ?: "0"),"user_type" to if(session==null) "legacy" else "msa","version_type" to "release","natives_directory" to natives.toAbsolutePath().toString(),"launcher_name" to "CollectiveLauncher","launcher_version" to "1.0","classpath" to cp.values.joinToString(File.pathSeparator){it.toAbsolutePath().toString()},"classpath_separator" to File.pathSeparator,"library_directory" to libs.toAbsolutePath().toString(),"user_properties" to "{}","auth_xuid" to (session?.xuid ?: "0"),"clientid" to (session?.clientId ?: ""))
 fun expand(s:String):String {var v=s;for((k,x) in replacements)v=v.replace("\u0024{$k}",x);check(!v.contains("\u0024{")){"Неизвестный параметр запуска: $v"};return v}
  val defaults=args(version.obj("arguments").arr("default-user-jvm")).map(::expand)
  val argv=mutableListOf(java);if(defaults.isEmpty())argv+="-Xmx3G" else argv+=defaults;argv+=args(version.obj("arguments").arr("jvm")).map(::expand);argv+=args(profile.obj("arguments").arr("jvm")).map(::expand);argv+=profile.str("mainClass");argv+=args(version.obj("arguments").arr("game")).map(::expand);argv+=args(profile.obj("arguments").arr("game")).map(::expand)
 log("Запуск Minecraft; журнал: $game/game.log")
 // Java argument files avoid the Windows command-line length limit.
  val argFile=try { Files.createTempFile(game,"launch-", ".args",PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------"))) } catch (_:UnsupportedOperationException) { Files.createTempFile(game,"launch-", ".args") }
  try {
   fun quoteArg(value:String)="\""+value.replace("\\","\\\\").replace("\"","\\\"")+"\""
   Files.writeString(argFile,argv.drop(1).joinToString("\n",postfix="\n"){quoteArg(it)},Charsets.UTF_8)
   val process=ProcessBuilder(java,"@"+argFile.toAbsolutePath().toString()).directory(game.toFile()).redirectErrorStream(true).redirectOutput(ProcessBuilder.Redirect.appendTo(game.resolve("game.log").toFile())).start()
    thread(isDaemon=true,name="launch-argfile-cleanup") {
     try { Thread.sleep(750L) } catch (_:InterruptedException) { Thread.currentThread().interrupt() }
     runCatching { Files.deleteIfExists(argFile) }
    }
   onGameStarted()
   try {
    val exit=process.waitFor();log("Minecraft завершился: код $exit")
   } catch (e:InterruptedException) {
    process.destroy()
    val exited=runCatching { process.waitFor(2,TimeUnit.SECONDS) }.getOrDefault(false)
    if(!exited) {
     process.destroyForcibly()
     runCatching { process.waitFor(2,TimeUnit.SECONDS) }
    }
    Thread.currentThread().interrupt()
    throw e
   }
  } finally { Files.deleteIfExists(argFile) }
}
fun main(argv: Array<String>) {
  if (argv.firstOrNull() == "--self-test") { check(javaMajor(Paths.get(System.getProperty("java.home"),"bin","java").toString()) >= 21); check(targets.size == 3); check(mavenPath("org.ow2.asm:asm:9.10.1") == "org/ow2/asm/asm/9.10.1/asm-9.10.1.jar"); val range=JsonParser.parseString("""{"rules":[{"action":"allow","os":{"name":"windows","versionRange":{"min":"10.0.17134"}}}]}""").asJsonObject;check(allowed(range,"10.0.19045","windows"));check(!allowed(range,"10.0.15000","windows")); println("self-test OK"); return }
 if (argv.firstOrNull() == "--java-test") { val required=argv.getOrNull(1)?.toInt() ?: 21; println("Java $required: ${JavaLocator.find(required)}"); return }
 if (argv.firstOrNull() == "--ui-test") { CollectiveUi.test(); return }
 if (argv.firstOrNull() == "--modrinth-test") { require(argv.size == 4); val results=Modrinth.search(argv[2],argv[1]); check(results.isNotEmpty()); println("search OK: "+results.first().title); Modrinth.install(argv[3],argv[1],Paths.get(System.getProperty("java.io.tmpdir"),"collective-mod-test")) { println(it) }; println("install OK"); return }
 if (argv.firstOrNull() == "--run") { require(argv.size == 5) { "--run VERSION ROOT USER JAVA" }; val target=targets.first { it.mc == argv[1] }; run(target, Paths.get(argv[2]), argv[3], argv[4], Paths.get("client-jars", "collective-${target.mc}.jar"), log=::println); return }
 CollectiveUi.start()
}
