import javafx.animation.Animation
import javafx.animation.Interpolator
import javafx.animation.RotateTransition
import javafx.application.ConditionalFeature
import javafx.application.Platform
import javafx.scene.AmbientLight
import javafx.scene.Group
import javafx.scene.PerspectiveCamera
import javafx.scene.PointLight
import javafx.scene.SceneAntialiasing
import javafx.scene.SubScene
import javafx.scene.paint.Color
import javafx.scene.paint.PhongMaterial
import javafx.scene.shape.MeshView
import javafx.scene.shape.TriangleMesh
import javafx.scene.transform.Rotate
import javafx.util.Duration
import kotlin.math.roundToInt
import kotlin.random.Random

object AnimatedTree {
    private data class Voxel(val x: Int, val y: Int, val z: Int) {
        operator fun plus(other: Voxel) = Voxel(x + other.x, y + other.y, z + other.z)
    }

    private data class Face(val normal: Voxel, val u: Voxel, val v: Voxel)
    private val faces = listOf(
        Face(Voxel(1,0,0), Voxel(0,1,0), Voxel(0,0,1)),
        Face(Voxel(-1,0,0), Voxel(0,0,1), Voxel(0,1,0)),
        Face(Voxel(0,1,0), Voxel(0,0,1), Voxel(1,0,0)),
        Face(Voxel(0,-1,0), Voxel(1,0,0), Voxel(0,0,1)),
        Face(Voxel(0,0,1), Voxel(1,0,0), Voxel(0,1,0)),
        Face(Voxel(0,0,-1), Voxel(0,1,0), Voxel(1,0,0))
    )
    private val palette = listOf(
        "#553343", "#704555", "#8c5666",
        "#be627f", "#da7999", "#ed91ad", "#f7aec5", "#ffcbda", "#a3a35b"
    )
    private var spin: RotateTransition? = null

    fun stop() {
        spin?.stop()
        spin = null
    }

    private fun geometry(): Map<Voxel, Int> {
        val random = Random(2718)
        val voxels = linkedMapOf<Voxel, Int>()
        fun branch(from: Voxel, to: Voxel, radius: Int) {
            for (step in 0..16) {
                val t = step / 16.0
                val center = Voxel(
                    (from.x + (to.x-from.x)*t).roundToInt(),
                    (from.y + (to.y-from.y)*t).roundToInt(),
                    (from.z + (to.z-from.z)*t).roundToInt()
                )
                for (x in -radius..radius) for (z in -radius..radius) {
                    if (x*x + z*z <= radius*radius+1)
                        voxels.putIfAbsent(center + Voxel(x,0,z), random.nextInt(3))
                }
            }
        }
        branch(Voxel(0,0,0), Voxel(0,9,0), 2)
        for ((x,z) in listOf(-4 to 0, 4 to 0, 0 to -4, 0 to 4, 2 to 2))
            branch(Voxel(0,2,0), Voxel(x,0,z), 1)
        for ((x,z) in listOf(-6 to -3, 5 to -4, -4 to 5, 5 to 4, 0 to 0))
            branch(Voxel(0,5,0), Voxel(x,11,z), 1)

        fun blossom(cx: Int, cy: Int, cz: Int, rx: Int, ry: Int, rz: Int) {
            for (x in -rx..rx) for (y in -ry..ry) for (z in -rz..rz) {
                val distance = x*x.toDouble()/(rx*rx) + y*y.toDouble()/(ry*ry) + z*z.toDouble()/(rz*rz)
                if (distance > 1.0 || (distance > 0.79 && random.nextInt(6) == 0)) continue
                val color = when (random.nextInt(24)) {
                    0 -> 8
                    in 1..3 -> 3
                    in 4..8 -> 4
                    in 9..16 -> 5
                    in 17..21 -> 6
                    else -> 7
                }
                voxels[Voxel(cx+x,cy+y,cz+z)] = color
            }
        }
        blossom(0,14,0,7,5,7)
        blossom(-5,12,-3,6,4,5)
        blossom(5,12,3,6,4,5)
        blossom(4,13,-4,5,4,5)
        blossom(-4,12,4,5,4,6)
        return voxels
    }

    private fun mesh(voxels: Map<Voxel, Int>): Group {
        val vertices = Array(palette.size) { ArrayList<Float>() }
        for ((voxel, color) in voxels) for (face in faces) {
            if (voxel + face.normal in voxels) continue
            for ((a,b) in listOf(-1 to -1, 1 to -1, 1 to 1, -1 to 1)) {
                val x = voxel.x + (face.normal.x + a*face.u.x + b*face.v.x)*0.5
                val y = voxel.y + (face.normal.y + a*face.u.y + b*face.v.y)*0.5
                val z = voxel.z + (face.normal.z + a*face.u.z + b*face.v.z)*0.5
                vertices[color].add((x*7).toFloat())
                vertices[color].add(((9.5-y)*7).toFloat())
                vertices[color].add((z*7).toFloat())
            }
        }
        return Group(palette.indices.filter { vertices[it].isNotEmpty() }.map { color ->
            val quads = vertices[color].size / 12
            val mesh = TriangleMesh().apply {
                points.setAll(*vertices[color].toFloatArray())
                texCoords.setAll(0f,0f)
                faces.setAll(*IntArray(quads*12) { index ->
                    if (index % 2 == 1) 0 else index/12*4 + intArrayOf(0,2,1,0,3,2)[index%12/2]
                })
                faceSmoothingGroups.setAll(*IntArray(quads*2))
            }
            MeshView(mesh).apply { material = PhongMaterial(Color.web(palette[color])) }
        })
    }

    fun create(): SubScene? {
        if (!Platform.isSupported(ConditionalFeature.SCENE3D)) return null
        val tree = mesh(geometry()).apply { rotationAxis = Rotate.Y_AXIS }
        spin = RotateTransition(Duration.seconds(14.0), tree).apply {
            byAngle = 360.0
            cycleCount = Animation.INDEFINITE
            interpolator = Interpolator.LINEAR
            play()
        }
        val tilted = Group(tree).apply { transforms.add(Rotate(-14.0, Rotate.X_AXIS)) }
        val root = Group(
            tilted,
            AmbientLight(Color.web("#a8a0a5")),
            PointLight(Color.web("#cbbdc6")).apply { translateX=-140.0; translateY=-170.0; translateZ=-220.0 },
            PointLight(Color.web("#715574")).apply { translateX=130.0; translateY=-65.0; translateZ=160.0 }
        )
        return SubScene(root,72.0,72.0,true,SceneAntialiasing.BALANCED).apply {
            fill = Color.TRANSPARENT
            camera = PerspectiveCamera(true).apply {
                nearClip = 0.1
                farClip = 1000.0
                translateZ = -340.0
                fieldOfView = 30.0
            }
        }
    }
}
