// ChocolaAudioBridge.cs
// One-click avatar hook: Chocola OSC → FX blend tree → Perplexity _VoiceAmp.
// Does NOT (and cannot) write Unity's global _AudioTexture — OSC has no GPU path.
// Perplexity Auto mode uses world AudioLink when present, else this Voice path.
//
// Menu: Tools/Aayuri/Chocola Audio Bridge
// Needs the VRChat Avatars SDK; compiled out elsewhere so the shader's own
// editor scripts still build in non-VRChat projects.
#if VRC_SDK_VRCSDK3

using UnityEngine;
using UnityEditor;
using UnityEditor.Animations;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using VRC.SDK3.Avatars.Components;
using VRC.SDK3.Avatars.ScriptableObjects;

public class ChocolaAudioBridge : EditorWindow
{
    GameObject avatarRoot;

    const string Folder     = "Assets/Chocola";
    const string AnimFolder = Folder + "/Anim";
    const string LayerName  = "ChocolaAudio";
    const string WeightParam = "ChocolaAudioWt";

    // All Aayuri audio-reactive shaders the bridge can drive.
    static readonly string[] ShaderNames = { "Aayuri/Perplexity", "Aayuri/SpectraAura", "Aayuri/Maple Eye", "Aayuri/LaserLink" };

    static readonly string[] OscParams  = { "ChocolaAmp", "Bass", "LowMid", "HighMid", "Treble" };
    static readonly string[] MatProps   = { "_VoiceAmp", "_VoiceBass", "_VoiceLow", "_VoiceHigh", "_VoiceTreble" };

    [MenuItem("Tools/Aayuri/Chocola Audio Bridge")]
    public static void Open()
    {
        var win = GetWindow<ChocolaAudioBridge>("Chocola Audio Bridge");
        win.minSize = new Vector2(460, 440);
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
        GUI.Label(banner, "CHOCOLA AUDIO BRIDGE", hs);
        EditorGUILayout.Space(8);

        EditorGUILayout.HelpBox(
            "Wires Chocola desktop audio into Perplexity without a texture hack.\n\n" +
            "OSC → expression params → FX blend tree → material _VoiceAmp / bands.\n" +
            "In AudioLink worlds the shader still prefers the world's music (Auto).\n" +
            "Elsewhere, Chocola takes over.",
            MessageType.Info);

        EditorGUILayout.Space(6);

        if (avatarRoot == null)
        {
            var descriptor = FindObjectOfType<VRCAvatarDescriptor>();
            if (descriptor != null) avatarRoot = descriptor.gameObject;
        }

        avatarRoot = (GameObject)EditorGUILayout.ObjectField("Avatar Root", avatarRoot, typeof(GameObject), true);

        EditorGUILayout.Space(8);
        DrawStatus();
        EditorGUILayout.Space(8);

        GUI.enabled = avatarRoot != null;
        if (GUILayout.Button("Install / Update Connector", GUILayout.Height(30)))
            Install();
        GUI.enabled = true;

        EditorGUILayout.Space(4);
        if (GUILayout.Button("Uninstall Connector", GUILayout.Height(26)))
            Uninstall();

        EditorGUILayout.Space(10);
        var tip = new GUIStyle(EditorStyles.miniLabel) { wordWrap = true };
        EditorGUILayout.LabelField("After install:", EditorStyles.boldLabel);
        EditorGUILayout.LabelField("1. Upload the avatar", tip);
        EditorGUILayout.LabelField("2. VRChat → Settings → OSC → Enabled", tip);
        EditorGUILayout.LabelField("3. Load this avatar once (writes OSC config)", tip);
        EditorGUILayout.LabelField("4. Chocola → Shader Audio → Send desktop audio", tip);
        EditorGUILayout.LabelField("5. Play music. Green echo = OSC live. Shader pulses.", tip);
    }

    void DrawStatus()
    {
        var tip = new GUIStyle(EditorStyles.miniLabel) { wordWrap = true };
        int nMat = 0, nRend = 0;
        bool hasDesc = false, hasFx = false, hasLayer = false;
        int nParams = 0;
        if (avatarRoot != null)
        {
            var d = avatarRoot.GetComponent<VRCAvatarDescriptor>();
            hasDesc = d != null;
            var fx = GetFx(d);
            hasFx = fx != null;
            hasLayer = fx != null && fx.layers.Any(l => l.name == LayerName);
            nParams = CountOscParams(d);
            List<Renderer> rends;
            FindPerplexity(avatarRoot, out nMat, out rends);
            nRend = rends.Count;
        }
        EditorGUILayout.LabelField("Status", EditorStyles.boldLabel);
        Line(hasDesc, "Avatar descriptor");
        Line(hasFx, "FX animator");
        Line(nParams == OscParams.Length, "OSC params  " + nParams + " / " + OscParams.Length);
        Line(hasLayer, "FX layer '" + LayerName + "'");
        Line(nRend > 0, "Aayuri shader renderers  " + nRend + "  (" + nMat + " materials)");
        if (avatarRoot != null && nRend == 0)
            EditorGUILayout.LabelField("No Aayuri/Perplexity, Aayuri/SpectraAura or Aayuri/Maple Eye materials on this avatar — params will still be added so OSC echo works, but the shaders won't move.", tip);
    }

    static void Line(bool ok, string label)
    {
        EditorGUILayout.BeginHorizontal();
        EditorGUILayout.LabelField(ok ? "✓" : "·", GUILayout.Width(18));
        EditorGUILayout.LabelField(label);
        EditorGUILayout.EndHorizontal();
    }

    void Install()
    {
        if (avatarRoot == null) return;
        string result = InstallFor(avatarRoot);

        EditorUtility.DisplayDialog("Chocola Audio Bridge",
            "Installed.\n\n" +
            "Expression params: ChocolaAmp, Bass, LowMid, HighMid, Treble (local, unsynced).\n" +
            "FX layer: " + LayerName + "\n\n" + result + "\n\n" +
            "Upload, enable OSC, load avatar, then Chocola → Shader Audio.",
            "OK");
    }

    // Shared one-click install path. Idempotent (params added once, FX layer
    // rebuilt). Returns a human-readable result for the caller's dialog.
    public static string InstallFor(GameObject root)
    {
        if (root == null) return "No avatar selected.";
        var d = root.GetComponent<VRCAvatarDescriptor>();
        if (d == null) return "No VRCAvatarDescriptor on '" + root.name + "'.";
        var fx = GetFx(d);
        if (fx == null) return "No FX animator on baseAnimationLayers — audio bridge skipped (aura still reacts to world AudioLink).";

        EnsureFolders();
        AddExpressionParams(d);
        AddAnimatorParams(fx);

        List<Renderer> rends;
        int nMat;
        FindPerplexity(root, out nMat, out rends);
        var paths = rends.Select(r => AnimationUtility.CalculateTransformPath(r.transform, root.transform)).ToArray();

        RemoveLayer(fx, LayerName);
        BuildLayer(fx, paths);

        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();

        if (nMat == 0)
            return "Chocola OSC params installed, but no Aayuri/Perplexity or Aayuri/SpectraAura materials were found — nothing to animate yet.";
        return "Chocola audio drives " + nMat + " Aayuri material(s) on " + rends.Count + " renderer(s).";
    }

    void Uninstall()
    {
        if (avatarRoot != null)
        {
            var d = avatarRoot.GetComponent<VRCAvatarDescriptor>();
            var fx = GetFx(d);
            if (fx != null) RemoveLayer(fx, LayerName);
            if (d != null && d.expressionParameters != null)
            {
                var ep = d.expressionParameters;
                ep.parameters = ep.parameters.Where(p => p != null && !OscParams.Contains(p.name)).ToArray();
                EditorUtility.SetDirty(ep);
            }
        }
        if (Directory.Exists(Folder))
        {
            AssetDatabase.DeleteAsset(Folder);
        }
        AssetDatabase.SaveAssets();
        AssetDatabase.Refresh();
        EditorUtility.DisplayDialog("Chocola Audio Bridge", "Connector removed.", "OK");
    }

    static AnimatorController GetFx(VRCAvatarDescriptor d)
    {
        if (d == null || d.baseAnimationLayers == null) return null;
        var layer = d.baseAnimationLayers.FirstOrDefault(l => l.type == VRCAvatarDescriptor.AnimLayerType.FX);
        return layer.animatorController as AnimatorController;
    }

    static int CountOscParams(VRCAvatarDescriptor d)
    {
        if (d == null || d.expressionParameters == null || d.expressionParameters.parameters == null) return 0;
        return d.expressionParameters.parameters.Count(p => p != null && OscParams.Contains(p.name));
    }

    static void FindPerplexity(GameObject root, out int nMat, out List<Renderer> rends)
    {
        nMat = 0;
        rends = new List<Renderer>();
        foreach (var r in root.GetComponentsInChildren<Renderer>(true))
        {
            var mats = r.sharedMaterials;
            if (mats == null) continue;
            bool hit = false;
            for (int i = 0; i < mats.Length; i++)
            {
                var m = mats[i];
                if (m != null && m.shader != null && System.Array.IndexOf(ShaderNames, m.shader.name) >= 0)
                {
                    nMat++;
                    hit = true;
                }
            }
            if (hit) rends.Add(r);
        }
    }

    static void EnsureFolders()
    {
        if (!AssetDatabase.IsValidFolder("Assets/Chocola"))
            AssetDatabase.CreateFolder("Assets", "Chocola");
        if (!AssetDatabase.IsValidFolder(AnimFolder))
            AssetDatabase.CreateFolder("Assets/Chocola", "Anim");
    }

    static void AddExpressionParams(VRCAvatarDescriptor d)
    {
        if (d.expressionParameters == null) return;
        var ep = d.expressionParameters;
        var list = ep.parameters != null ? ep.parameters.ToList() : new List<VRCExpressionParameters.Parameter>();
        foreach (var name in OscParams)
        {
            if (list.Any(p => p != null && p.name == name)) continue;
            list.Add(new VRCExpressionParameters.Parameter
            {
                name = name,
                valueType = VRCExpressionParameters.ValueType.Float,
                defaultValue = 0f,
                saved = false,
                networkSynced = false
            });
        }
        ep.parameters = list.ToArray();
        EditorUtility.SetDirty(ep);
    }

    static void AddAnimatorParams(AnimatorController fx)
    {
        var have = new HashSet<string>(fx.parameters.Select(p => p.name));
        foreach (var name in OscParams)
        {
            if (have.Contains(name)) continue;
            fx.AddParameter(name, AnimatorControllerParameterType.Float);
            have.Add(name);
        }
        if (!have.Contains(WeightParam))
        {
            fx.AddParameter(new AnimatorControllerParameter
            {
                name = WeightParam,
                type = AnimatorControllerParameterType.Float,
                defaultFloat = 1f
            });
        }
    }

    static void RemoveLayer(AnimatorController fx, string name)
    {
        for (int i = fx.layers.Length - 1; i >= 0; i--)
        {
            if (fx.layers[i].name == name)
                fx.RemoveLayer(i);
        }
    }

    static AnimationClip MakeClip(string fileName, string[] rendererPaths, string matProp, float value)
    {
        var clip = new AnimationClip { name = fileName, frameRate = 60 };
        foreach (var path in rendererPaths)
        {
            var curve = AnimationCurve.Constant(0f, 1f / 60f, value);
            AnimationUtility.SetEditorCurve(clip, new EditorCurveBinding
            {
                path = path,
                type = typeof(SkinnedMeshRenderer),
                propertyName = "material." + matProp
            }, curve);
            AnimationUtility.SetEditorCurve(clip, new EditorCurveBinding
            {
                path = path,
                type = typeof(MeshRenderer),
                propertyName = "material." + matProp
            }, curve);
        }
        var assetPath = AnimFolder + "/" + fileName + ".anim";
        var existing = AssetDatabase.LoadAssetAtPath<AnimationClip>(assetPath);
        if (existing != null) AssetDatabase.DeleteAsset(assetPath);
        AssetDatabase.CreateAsset(clip, assetPath);
        return clip;
    }

    static void BuildLayer(AnimatorController fx, string[] rendererPaths)
    {
        // Empty path list still builds a valid layer so params exist; clips just have no curves.
        var children = new ChildMotion[OscParams.Length];
        for (int i = 0; i < OscParams.Length; i++)
        {
            var c0 = MakeClip(OscParams[i] + "_0", rendererPaths, MatProps[i], 0f);
            var c1 = MakeClip(OscParams[i] + "_1", rendererPaths, MatProps[i], 1f);
            var oneD = new BlendTree
            {
                name = OscParams[i],
                blendType = BlendTreeType.Simple1D,
                blendParameter = OscParams[i],
                useAutomaticThresholds = false,
                hideFlags = HideFlags.HideInHierarchy
            };
            oneD.AddChild(c0, 0f);
            oneD.AddChild(c1, 1f);
            AssetDatabase.AddObjectToAsset(oneD, fx);
            children[i] = new ChildMotion
            {
                motion = oneD,
                directBlendParameter = WeightParam,
                timeScale = 1f,
                threshold = 0f
            };
        }

        var root = new BlendTree
        {
            name = LayerName,
            blendType = BlendTreeType.Direct,
            hideFlags = HideFlags.HideInHierarchy
        };
        root.children = children;
        AssetDatabase.AddObjectToAsset(root, fx);

        fx.AddLayer(LayerName);
        var layers = fx.layers;
        int idx = layers.Length - 1;
        layers[idx].defaultWeight = 1f;
        layers[idx].iKPass = false;
        fx.layers = layers;

        var sm = fx.layers[idx].stateMachine;
        sm.hideFlags = HideFlags.HideInHierarchy;
        var state = sm.AddState(LayerName, new Vector3(300, 0, 0));
        state.motion = root;
        state.writeDefaultValues = false;
        sm.defaultState = state;
        EditorUtility.SetDirty(fx);
    }
}
#endif
