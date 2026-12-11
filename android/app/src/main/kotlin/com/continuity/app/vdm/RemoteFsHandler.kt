package com.continuity.app.vdm

import android.util.Log
import com.continuity.proto.FsEntry
import com.continuity.proto.FsRequest
import com.continuity.proto.FsResponse
import com.google.protobuf.ByteString
import java.io.File
import java.io.RandomAccessFile

/**
 * Executes remote filesystem RPCs against /storage/emulated/0 inside Shizuku (uid 2000).
 */
object RemoteFsHandler {
    private const val TAG = "RemoteFsHandler"
    private const val MAX_READ_BYTES = 512 * 1024

    private const val ENOENT = 2
    private const val EIO = 5
    private const val EACCES = 13
    private const val EEXIST = 17
    private const val ENOTDIR = 20
    private const val EISDIR = 21
    private const val EINVAL = 22
    private const val ENOTEMPTY = 39

    private val rootDir: File by lazy {
        val sd = File("/storage/emulated/0")
        runCatching { sd.canonicalFile }.getOrElse { sd }
    }

    private fun resolve(relPath: String): File? {
        val cleaned = relPath.trimStart('/')
        val target = if (cleaned.isEmpty()) rootDir else File(rootDir, cleaned)
        val canon = runCatching { target.canonicalFile }.getOrNull() ?: return null
        val rootPath = rootDir.path
        if (canon.path != rootPath && !canon.path.startsWith("$rootPath/")) {
            return null
        }
        return canon
    }

    private fun toEntry(file: File, nameOverride: String? = null): FsEntry {
        val st = runCatching { android.system.Os.stat(file.path) }.getOrNull()
        val isDir = if (st != null) {
            android.system.OsConstants.S_ISDIR(st.st_mode)
        } else {
            file.isDirectory
        }
        val size = if (isDir) {
            0L
        } else {
            (st?.st_size ?: file.length()).coerceAtLeast(0L)
        }
        val mtimeSec = (st?.st_mtime ?: (file.lastModified() / 1000L)).coerceAtLeast(0L)
        val mode = if (isDir) 0b111_101_101 else 0b110_100_100 // 0755 / 0644
        return FsEntry.newBuilder()
            .setName(nameOverride ?: file.name)
            .setIsDir(isDir)
            .setSize(size)
            .setMtimeSec(mtimeSec)
            .setMode(mode)
            .build()
    }

    fun serveSocket(pfd: android.os.ParcelFileDescriptor) {
        Thread({
            try {
                pfd.use { fd ->
                    val input = java.io.DataInputStream(java.io.BufferedInputStream(java.io.FileInputStream(fd.fileDescriptor)))
                    val output = java.io.DataOutputStream(java.io.BufferedOutputStream(java.io.FileOutputStream(fd.fileDescriptor)))
                    while (true) {
                        val len = try {
                            input.readInt()
                        } catch (_: java.io.EOFException) {
                            break
                        }
                        if (len <= 0 || len > 8 * 1024 * 1024) break
                        val req = ByteArray(len)
                        input.readFully(req)
                        val resp = handle(req)
                        output.writeInt(resp.size)
                        if (resp.isNotEmpty()) {
                            output.write(resp)
                        }
                        output.flush()
                    }
                }
            } catch (e: Exception) {
                Log.w(TAG, "FS socket loop ended: ${e.message}")
            }
        }, "RemoteFsSocket").start()
    }

    private fun errResp(errno: Int, msg: String): ByteArray =
        FsResponse.newBuilder()
            .setErrnoCode(errno)
            .setError(msg)
            .build()
            .toByteArray()

    fun handle(reqBytes: ByteArray): ByteArray {
        val req = try {
            FsRequest.parseFrom(reqBytes)
        } catch (e: Exception) {
            return errResp(EINVAL, e.message ?: "invalid FsRequest")
        }

        return try {
            when (req.opCase) {
                FsRequest.OpCase.STAT -> {
                    val f = resolve(req.stat.path) ?: return errResp(EACCES, "Invalid path")
                    if (!f.exists()) return errResp(ENOENT, "No such file or directory")
                    FsResponse.newBuilder().setErrnoCode(0).setEntry(toEntry(f)).build().toByteArray()
                }

                FsRequest.OpCase.READ_DIR -> {
                    val f = resolve(req.readDir.path) ?: return errResp(EACCES, "Invalid path")
                    if (!f.exists()) return errResp(ENOENT, "No such directory")
                    if (!f.isDirectory) return errResp(ENOTDIR, "Not a directory")
                    val children = f.listFiles() ?: return errResp(EACCES, "Cannot list directory")
                    val b = FsResponse.newBuilder().setErrnoCode(0)
                    for (child in children) {
                        b.addEntries(toEntry(child))
                    }
                    b.build().toByteArray()
                }

                FsRequest.OpCase.READ -> {
                    val r = req.read
                    val f = resolve(r.path) ?: return errResp(EACCES, "Invalid path")
                    if (!f.exists()) return errResp(ENOENT, "No such file")
                    if (f.isDirectory) return errResp(EISDIR, "Is a directory")
                    val want = r.len.coerceAtMost(MAX_READ_BYTES)
                    if (want <= 0) {
                        return FsResponse.newBuilder().setErrnoCode(0).setData(ByteString.EMPTY).build().toByteArray()
                    }
                    RandomAccessFile(f, "r").use { raf ->
                        val fileLen = raf.length()
                        if (r.offset >= fileLen) {
                            return FsResponse.newBuilder().setErrnoCode(0).setData(ByteString.EMPTY).build().toByteArray()
                        }
                        val toRead = minOf(want.toLong(), fileLen - r.offset).toInt()
                        val buf = ByteArray(toRead)
                        raf.seek(r.offset)
                        val n = raf.read(buf)
                        val bs = if (n > 0) ByteString.copyFrom(buf, 0, n) else ByteString.EMPTY
                        FsResponse.newBuilder().setErrnoCode(0).setData(bs).build().toByteArray()
                    }
                }

                FsRequest.OpCase.WRITE -> {
                    val w = req.write
                    val f = resolve(w.path) ?: return errResp(EACCES, "Invalid path")
                    if (f.isDirectory) return errResp(EISDIR, "Is a directory")
                    if (!f.exists()) {
                        if (!w.create) return errResp(ENOENT, "No such file")
                        f.parentFile?.mkdirs()
                        if (!f.createNewFile()) return errResp(EIO, "Create failed")
                    }
                    RandomAccessFile(f, "rw").use { raf ->
                        if (w.truncate) raf.setLength(0L)
                        val bytes = w.data.toByteArray()
                        raf.seek(w.offset)
                        raf.write(bytes)
                        FsResponse.newBuilder()
                            .setErrnoCode(0)
                            .setWritten(bytes.size)
                            .setEntry(toEntry(f))
                            .build()
                            .toByteArray()
                    }
                }

                FsRequest.OpCase.MKDIR -> {
                    val f = resolve(req.mkdir.path) ?: return errResp(EACCES, "Invalid path")
                    if (f.exists()) return errResp(EEXIST, "Already exists")
                    if (!f.mkdirs()) return errResp(EIO, "mkdir failed")
                    FsResponse.newBuilder().setErrnoCode(0).setEntry(toEntry(f)).build().toByteArray()
                }

                FsRequest.OpCase.UNLINK -> {
                    val f = resolve(req.unlink.path) ?: return errResp(EACCES, "Invalid path")
                    if (!f.exists()) return errResp(ENOENT, "No such file or directory")
                    if (f.path == rootDir.path) return errResp(EACCES, "Cannot remove root")
                    if (f.isDirectory && (f.list()?.isNotEmpty() == true)) {
                        return errResp(ENOTEMPTY, "Directory not empty")
                    }
                    if (!f.delete()) return errResp(EIO, "delete failed")
                    FsResponse.newBuilder().setErrnoCode(0).build().toByteArray()
                }

                FsRequest.OpCase.RENAME -> {
                    val rn = req.rename
                    val src = resolve(rn.fromPath) ?: return errResp(EACCES, "Invalid source path")
                    val dst = resolve(rn.toPath) ?: return errResp(EACCES, "Invalid dest path")
                    if (!src.exists()) return errResp(ENOENT, "No such file or directory")
                    if (dst.exists()) dst.delete()
                    if (!src.renameTo(dst)) return errResp(EIO, "rename failed")
                    FsResponse.newBuilder().setErrnoCode(0).setEntry(toEntry(dst)).build().toByteArray()
                }

                FsRequest.OpCase.TRUNCATE -> {
                    val tr = req.truncate
                    val f = resolve(tr.path) ?: return errResp(EACCES, "Invalid path")
                    if (!f.exists()) return errResp(ENOENT, "No such file")
                    if (f.isDirectory) return errResp(EISDIR, "Is a directory")
                    RandomAccessFile(f, "rw").use { raf ->
                        raf.setLength(tr.size)
                    }
                    FsResponse.newBuilder().setErrnoCode(0).setEntry(toEntry(f)).build().toByteArray()
                }

                else -> errResp(EINVAL, "Unsupported FS op")
            }
        } catch (e: SecurityException) {
            Log.w(TAG, "SecurityException on ${req.opCase}: ${e.message}")
            errResp(EACCES, e.message ?: "Permission denied")
        } catch (e: Exception) {
            Log.w(TAG, "Fs op ${req.opCase} failed: ${e.message}")
            errResp(EIO, e.message ?: "I/O error")
        }
    }
}
