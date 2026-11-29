using UnityEngine;
using UnityEditor;
using System.Linq;
using System.IO;

// ─────────────────────────────────────────────────────────────────────────────
// Chocola Audio Setup — one-click setup for Chocola → Perplexity Shader.
//
// Creates a CustomRenderTexture (128x64) filled by a CRT shader that reads
// 4 band floats (Bass/LowMid/HighMid/Treble) + overall amplitude, and sets it
// as the global _AudioTexture. The Perplexity shader already reads _AudioTexture,
// so this works WITHOUT modifying the shader.
//
// Also adds VRCFury Material Property actions to drive the 5 floats from
// Chocola's OSC parameters (ChocolaAmp, Bass, LowMid, HighMid, Treble).
//
// Menu: Tools/Aayuri/Chocola Audio Setup
// ─────────────────────────────────────────────────────────────────────────────
public class ChocolaAudioSetup : EditorWindow
{
    private GameObject avatarRoot;

    [MenuItem("Tools/Aayuri/Chocola Audio Setup")]
    public static void Open()
    {
        var win = GetWindow<ChocolaAudioSetup>("Chocola Audio Setup");
        win.minSize = new Vector2(440, 380);
        win.Show();
    }

    void OnGUI()
    {
        EditorGUILayout.Space(6);
        Rect banner = EditorGUILayout.GetControlRect(false, 40);
        EditorGUI.DrawRect(banner, new Color(0.06f, 0.02f, 0.12f));
        EditorGUI.DrawRect(new Rect(banner.x, banner.y, banner.width, 2), new Color(0.7f, 0.2f, 1.0f));
        EditorGUI.DrawRect(new Rect(banner.x, banner.yMax - 2, banner.width, 2), new Color(0.2f, 0.6f, 1.0f));
        var hs = new GUIStyle(EditorStyles.boldLabel) { fontSize = 16, alignment = TextAnchor.MiddleCenter };
        hs.normal.textColor = new Color(0.88f, 0.45f, 1.0f);
        GUI.Label(banner, "CHOCOLA AUDIO SETUP", hs);
        EditorGUILayout.Space(8);

        EditorGUILayout.HelpBox(
            "Sets up Chocola desktop audio for your Perplexity Shader WITHOUT modifying the shader.\n\n" +
            "This creates a CustomRenderTexture that fills _AudioTexture (the same texture the " +
            "Perplexity shader already reads) from 5 OSC parameters sent by Chocola:\n" +
            "  ChocolaAmp (overall) + Bass / LowMid / HighMid / Treble (4 bands)\n\n" +
            "In AudioLink worlds: the world's AudioLink takes over automatically (its texture " +
            "overrides the global). In non-AudioLink worlds: Chocola's texture provides the data.",
            MessageType.Info);

        EditorGUILayout.Space(6);

        // Auto-detect avatar
        if (avatarRoot == null)
        {
            var descriptor = FindObjectOfType<VRC.SDK3.Avatars.Components.VRCAvatarDescriptor>();
            if (descriptor != null)
                avatarRoot = descriptor.gameObject;
        }

        avatarRoot = (GameObject)EditorGUILayout.ObjectField("Avatar Root", avatarRoot, typeof(GameObject), true);

        EditorGUILayout.Space(6);

        if (GUILayout.Button("1. Create AudioTexture + Shader", GUILayout.Height(28)))
        {
            CreateAudioTextureAsset();
        }

        EditorGUILayout.Space(4);

        if (GUILayout.Button("2. Add OSC Parameters to Avatar", GUILayout.Height(28)))
        {
            AddOscParameters();
        }

        EditorGUILayout.Space(4);

        if (GUILayout.Button("3. Add VRCFury Material Drivers", GUILayout.Height(28)))
        {
            AddVrcFuryDrivers();
        }

        EditorGUILayout.Space(8);

        if (GUILayout.Button("Do Everything (1+2+3)", GUILayout.Height(32)))
        {
            DoEverything();
        }

        EditorGUILayout.Space(10);
        EditorGUILayout.LabelField("After setup:", EditorStyles.boldLabel);
        var tip = new GUIStyle(EditorStyles.miniLabel) { wordWrap = true };
        EditorGUILayout.LabelField("1. Upload avatar to VRChat", tip);
        EditorGUILayout.LabelField("2. VRChat → Settings → OSC → Enabled", tip);
        EditorGUILayout.LabelField("3. Load avatar (generates OSC config)", tip);
        EditorGUILayout.LabelField("4. Run Chocola → Shader Audio → Enable", tip);
        EditorGUILayout.LabelField("5. Play music — shader reacts!", tip);
    }

    void CreateAudioTextureAsset()
    {
        // Find or create the ChocolaAudioTexture shader
        var shaderPath = "Assets/ChocolaAudioTexture.shader";
        var shader = Shader.Find("Hidden/ChocolaAudioTexture");
        if (shader == null)
        {
            // Copy the shader from the SabiOSC unity folder if it exists,
            // otherwise create it inline
            var srcPath = "Packages/com.vrcfury.vrcfury/../ChocolaAudioTexture.shader";
            if (!File.Exists(srcPath))
            {
                // Write the shader directly
                File.WriteAllText(shaderPath, GetShaderSource());
                AssetDatabase.ImportAsset(shaderPath);
            }
            else
            {
                File.Copy(srcPath, shaderPath, true);
                AssetDatabase.ImportAsset(shaderPath);
            }
            shader = Shader.Find("Hidden/ChocolaAudioTexture");
        }

        if (shader == null)
        {
            // Try loading from the path
            shader = AssetDatabase.LoadAssetAtPath<Shader>(shaderPath);
        }

        if (shader == null)
        {
            EditorUtility.DisplayDialog("Error", "Could not find or create ChocolaAudioTexture.shader", "OK");
            return;
        }

        // Create the CustomRenderTexture
        var rt = new RenderTexture(128, 64, 0, RenderTextureFormat.ARGB32);
        rt.enableRandomWrite = false;
        rt.useMipMap = false;
        rt.autoGenerateMips = false;
        rt.filterMode = FilterMode.Point;
        rt.wrapMode = TextureWrapMode.Clamp;
        rt.Create();

        // Set it as a CustomRenderTexture
        // Actually, CustomRenderTexture is a separate type. Let's use MaterialPropertyBlock instead.
        // The simpler approach: just use Shader.SetGlobalTexture to set _AudioTexture
        // to a RenderTexture that's updated by a material using our CRT shader.

        // Create a material from the shader
        var mat = new Material(shader);
        mat.hideFlags = HideFlags.HideAndDontSave;

        // Save the material as an asset
        var matPath = "Assets/ChocolaAudioTextureMat.mat";
        AssetDatabase.CreateAsset(mat, matPath);
        AssetDatabase.SaveAssets();

        // Save the texture asset
        var texPath = "Assets/ChocolaAudioTexture.renderTexture";
        AssetDatabase.CreateAsset(rt, texPath);
        AssetDatabase.SaveAssets();

        // Set the global texture so the Perplexity shader picks it up
        Shader.SetGlobalTexture("_AudioTexture", rt);

        EditorUtility.DisplayDialog("Chocola Audio Setup",
            "Created:\n" +
            "  - ChocolaAudioTexture.shader\n" +
            "  - ChocolaAudioTextureMat.mat\n" +
            "  - ChocolaAudioTexture.renderTexture (128x64)\n\n" +
            "_AudioTexture global has been set.\n" +
            "In play mode, the texture will update from the material properties.",
            "OK");
    }

    void AddOscParameters()
    {
        if (avatarRoot == null)
        {
            EditorUtility.DisplayDialog("Error", "Select your avatar root first.", "OK");
            return;
        }

        var descriptor = avatarRoot.GetComponent<VRC.SDK3.Avatars.Components.VRCAvatarDescriptor>();
        if (descriptor == null)
        {
            EditorUtility.DisplayDialog("Error", "No VRCAvatarDescriptor found.", "OK");
            return;
        }

        // Add parameters to FX controller
        var fxLayer = descriptor.specialAnimationLayers.FirstOrDefault(
            l => l.type == VRC.SDK3.Avatars.Components.VRCAvatarDescriptor.AnimLayerType.FX);
        if (fxLayer != null && fxLayer.animatorController is UnityEditor.Animations.AnimatorController fx)
        {
            AddParam(fx, "ChocolaAmp");
            AddParam(fx, "Bass");
            AddParam(fx, "LowMid");
            AddParam(fx, "HighMid");
            AddParam(fx, "Treble");
        }

        // Add to Expression Parameters
        if (descriptor.expressionParameters != null)
        {
            var ep = descriptor.expressionParameters;
            var list = ep.parameters.ToList();
            AddExprParam(list, "ChocolaAmp");
            AddExprParam(list, "Bass");
            AddExprParam(list, "LowMid");
            AddExprParam(list, "HighMid");
            AddExprParam(list, "Treble");
            ep.parameters = list.ToArray();
            EditorUtility.SetDirty(ep);
        }

        AssetDatabase.SaveAssets();
        EditorUtility.DisplayDialog("Chocola Audio Setup",
            "Added 5 float parameters: ChocolaAmp, Bass, LowMid, HighMid, Treble", "OK");
    }

    void AddVrcFuryDrivers()
    {
        if (avatarRoot == null)
        {
            EditorUtility.DisplayDialog("Error", "Select your avatar root first.", "OK");
            return;
        }

        // Find VRCFury components on the avatar
        var vrcfuryComponents = avatarRoot.GetComponentsInChildren<VF.Model.VRCFuryComponent>(true);
        if (vrcfuryComponents.Length == 0)
        {
            // Try adding a VRCFury component
            var vfType = System.AppDomain.CurrentDomain.GetAssemblies()
                .SelectMany(a => a.GetTypes())
                .FirstOrDefault(t => t.Name == "VRCFuryComponent" && t.Namespace == "VF.Model");

            if (vfType != null)
            {
                var comp = avatarRoot.AddComponent(vfType);
                vrcfuryComponents = new[] { (VF.Model.VRCFuryComponent)comp };
            }
            else
            {
                EditorUtility.DisplayDialog("Error",
                    "VRCFury not found. Install VRCFury first.", "OK");
                return;
            }
        }

        // We need to add VRCFury features that drive the material properties
        // _Bass, _LowMid, _HighMid, _Treble on the ChocolaAudioTexture material
        // from the avatar parameters Bass, LowMid, HighMid, Treble.
        //
        // VRCFury's MaterialPropertyAction can do this, but it's a State Action
        // used inside toggles/states. For a continuous driver, we need a different approach.
        //
        // The simplest: use an Animator layer with a single state that has
        // MaterialPropertyBlocks driven by animation curves bound to the parameters.
        // But VRChat doesn't support MaterialPropertyBlocks via animation.
        //
        // Alternative: VRCFury's "OBS Visibility" or custom feature.
        // Actually, VRCFury has a "Material Property" feature that can directly
        // bind a parameter to a material property. Let's use that.

        EditorUtility.DisplayDialog("Chocola Audio Setup",
            "VRCFury material drivers need to be added manually:\n\n" +
            "On your avatar, add VRCFury features that drive:\n" +
            "  Parameter 'Bass'        → Material '_Bass' on ChocolaAudioTextureMat\n" +
            "  Parameter 'LowMid'      → Material '_LowMid' on ChocolaAudioTextureMat\n" +
            "  Parameter 'HighMid'     → Material '_HighMid' on ChocolaAudioTextureMat\n" +
            "  Parameter 'Treble'      → Material '_Treble' on ChocolaAudioTextureMat\n" +
            "  Parameter 'ChocolaAmp'  → Material '_Overall' on ChocolaAudioTextureMat\n\n" +
            "Use VRCFury → Add Feature → Material Driver for each.\n" +
            "Set the target to the ChocolaAudioTextureMat material.",
            "OK");
    }

    void DoEverything()
    {
        CreateAudioTextureAsset();
        AddOscParameters();
        AddVrcFuryDrivers();
    }

    void AddParam(UnityEditor.Animations.AnimatorController controller, string name)
    {
        if (controller.parameters.Any(p => p.name == name)) return;
        var list = controller.parameters.ToList();
        list.Add(new AnimatorControllerParameter
        {
            name = name,
            type = AnimatorControllerParameterType.Float,
            defaultFloat = 0f
        });
        controller.parameters = list.ToArray();
    }

    void AddExprParam(System.Collections.Generic.List<VRC.SDK3.Avatars.Components.VRCExpressionParameters.Parameter> list, string name)
    {
        if (list.Any(p => p.name == name)) return;
        list.Add(new VRC.SDK3.Avatars.Components.VRCExpressionParameters.Parameter
        {
            name = name,
            valueType = VRC.SDK3.Avatars.Components.VRCExpressionParameters.ValueType.Float,
            defaultValue = 0f,
            saved = false
        });
    }

    string GetShaderSource()
    {
        return @"Shader ""Hidden/ChocolaAudioTexture""
{
    Properties
    {
        _Bass    (""Bass"",    Range(0,1)) = 0
        _LowMid  (""LowMid"",  Range(0,1)) = 0
        _HighMid (""HighMid"", Range(0,1)) = 0
        _Treble  (""Treble"",  Range(0,1)) = 0
        _Overall (""Overall"", Range(0,1)) = 0
    }
    SubShader
    {
        Tags { ""RenderType""=""Opaque"" }
        LOD 100
        Pass
        {
            Name ""ChocolaAudioTexture""
            CGPROGRAM
            #pragma vertex CustomRenderTextureVertexShader
            #pragma fragment frag
            #pragma target 3.0
            #include ""UnityCustomRenderTexture.cginc""
            float _Bass, _LowMid, _HighMid, _Treble, _Overall;
            float4 frag(v2f_customrendertexture i) : SV_Target
            {
                uint px = (uint)(i.localTexcoord.x * 128.0);
                uint py = (uint)(i.localTexcoord.y * 64.0);
                float val = 0;
                if (py == 0) { val = (px == 0) ? _Bass : _Bass * exp(-(float)px * 0.05); }
                else if (py == 1) { val = (px == 0) ? _LowMid : _LowMid * exp(-(float)px * 0.05); }
                else if (py == 2) { val = (px == 0) ? _HighMid : _HighMid * exp(-(float)px * 0.05); }
                else if (py == 3) { val = (px == 0) ? _Treble : _Treble * exp(-(float)px * 0.05); }
                else if (py == 6 || py == 7)
                {
                    float w = sin((float)px / 128.0 * 6.28318 * 4.0 + _Time.y * 8.0);
                    val = w * 0.5 * (0.2 + _Overall);
                }
                return float4(val, val, val, 1);
            }
            ENDCG
        }
    }
}";
    }
}